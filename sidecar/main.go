// Command joney-sidecar holds the WhatsApp session and nothing else.
//
// It owns exactly two things: the whatsmeow client, and the device and key
// store that client needs. It has no message store, no chat model, no
// formatting and no opinions. Everything it learns leaves as a frame; everything
// it is asked to do arrives as a frame.
//
// Frames are newline-delimited JSON. They travel over a named pipe when the
// backend passes -socket, and over stdin/stdout otherwise. docs/sidecar.md
// lists them.
package main

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"sync"
	"syscall"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waLog "go.mau.fi/whatsmeow/util/log"

	_ "modernc.org/sqlite"
)

// writer is the one door frames leave by. One lock, so two goroutines cannot
// interleave halves of a line.
type writer struct {
	mu  sync.Mutex
	enc *json.Encoder
}

func newWriter(w io.Writer) *writer { return &writer{enc: json.NewEncoder(w)} }

func (w *writer) send(f Frame) {
	w.mu.Lock()
	defer w.mu.Unlock()
	_ = w.enc.Encode(f)
}

func main() {
	dataDir := flag.String("data", "", "directory holding the session database")
	socket := flag.String("socket", "", "named pipe to listen on; empty means stdin/stdout")
	flag.Parse()

	if *dataDir == "" {
		base := os.Getenv("JONEY_HOME")
		if base == "" {
			local := os.Getenv("LOCALAPPDATA")
			if local == "" {
				local = os.TempDir()
			}
			base = filepath.Join(local, "joney")
		}
		*dataDir = filepath.Join(base, "session")
	}
	if err := os.MkdirAll(*dataDir, 0o700); err != nil {
		fmt.Fprintf(os.Stderr, "joney-sidecar: cannot create %s: %v\n", *dataDir, err)
		os.Exit(2)
	}
	dbPath := filepath.Join(*dataDir, "session.db")

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	// The transport is chosen before anything is said, because the first frame
	// has to go out on the right one.
	var in io.Reader = os.Stdin
	var out io.Writer = os.Stdout
	if *socket != "" {
		conn, err := listenPipe(*socket)
		if err != nil {
			fmt.Fprintf(os.Stderr, "joney-sidecar: %v\n", err)
			os.Exit(1)
		}
		defer conn.Close()
		in, out = conn, conn
	}

	outw := newWriter(out)

	sess, err := openSession(ctx, dbPath, outw)
	if err != nil {
		outw.send(Frame{T: "error", What: "open_store", Why: err.Error()})
		os.Exit(1)
	}

	outw.send(Frame{T: "ready", Store: dbPath, Paired: sess.paired(), Me: sess.me()})

	go sess.run(ctx)

	// One JSON frame per line. EOF means the backend went away, and the session
	// must not outlive it.
	scanner := bufio.NewScanner(in)
	scanner.Buffer(make([]byte, 0, 64*1024), 8*1024*1024)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			continue
		}
		var req struct {
			T string `json:"t"`
		}
		if err := json.Unmarshal([]byte(line), &req); err != nil {
			outw.send(Frame{T: "error", What: "bad_frame", Why: err.Error()})
			continue
		}
		switch req.T {
		case "pair_start":
			go sess.pair(ctx)
		case "state":
			sess.reportState()
		case "list_chats":
			sess.listChats()
		case "send_text":
			var body struct {
				To          string `json:"to"`
				Text        string `json:"text"`
				ClientID    string `json:"client_id"`
				ReplyTo     string `json:"reply_to"`
				ReplySender string `json:"reply_sender"`
				ReplyText   string `json:"reply_text"`
				Forwarded   bool   `json:"forwarded"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "send_text", Why: err.Error()})
				continue
			}
			go sess.sendText(ctx, body.To, body.Text, body.ReplyTo, body.ReplySender, body.ReplyText, body.Forwarded, body.ClientID)
		case "send_poll":
			var body struct {
				To         string   `json:"to"`
				Question   string   `json:"question"`
				Options    []string `json:"options"`
				MaxAnswers int      `json:"max_answers"`
				ClientID   string   `json:"client_id"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "send_poll", Why: err.Error()})
				continue
			}
			go sess.sendPoll(ctx, body.To, body.Question, body.Options, body.MaxAnswers, body.ClientID)
		case "send_media":
			var body struct {
				To        string `json:"to"`
				Path      string `json:"path"`
				Kind      string `json:"kind"`
				Caption   string `json:"caption"`
				ClientID  string `json:"client_id"`
				Forwarded bool   `json:"forwarded"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "send_media", Why: err.Error()})
				continue
			}
			go sess.sendMedia(ctx, body.To, body.Path, body.Kind, body.Caption, body.Forwarded, body.ClientID)
		case "download_media":
			var body struct {
				Chat string `json:"chat"`
				ID   string `json:"id"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "download_media", Why: err.Error()})
				continue
			}
			go sess.downloadMedia(ctx, body.Chat, body.ID)
		case "media_tile":
			var body struct {
				Path string `json:"path"`
				Cols int    `json:"cols"`
				Rows int    `json:"rows"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "media_tile", Why: err.Error()})
				continue
			}
			// Decoding is done here rather than in the client: Go has the image
			// decoders in its standard library, and the Rust side stays free of an
			// image stack it would have to pay for in every frame it draws.
			rgb, w, h, err := decodeTile(body.Path, body.Cols, body.Rows)
			if err != nil {
				outw.send(Frame{T: "error", What: "media_tile", Why: err.Error(), Path: body.Path})
				continue
			}
			outw.send(Frame{T: "tile", Path: body.Path, Width: w, Height: h, RGB: rgb})
		case "channel_messages":
			var body struct {
				ID     string `json:"id"`
				Before string `json:"before"`
				Count  int    `json:"count"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "channel_messages", Why: err.Error()})
				continue
			}
			if body.Count <= 0 {
				body.Count = 30
			}
			go sess.channelMessages(ctx, body.ID, body.Before, body.Count)
		case "send_status":
			var body struct {
				Text       string `json:"text"`
				Background string `json:"background"`
				Font       string `json:"font"`
				Path       string `json:"path"`
				Kind       string `json:"kind"`
				ClientID   string `json:"client_id"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "send_status", Why: err.Error()})
				continue
			}
			go sess.sendStatus(ctx, body.Text, body.Background, body.Font, body.Path, body.Kind, body.ClientID)
		case "channel_follow", "channel_mute":
			var body struct {
				ID string `json:"id"`
				On bool   `json:"on"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "channel", Why: err.Error()})
				continue
			}
			if req.T == "channel_follow" {
				go sess.channelFollow(ctx, body.ID, body.On)
			} else {
				go sess.channelMute(ctx, body.ID, body.On)
			}
		case "blocklist":
			go sess.blocklist(ctx)
		case "block":
			var body struct {
				JID string `json:"jid"`
				On  bool   `json:"on"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "block", Why: err.Error()})
				continue
			}
			go sess.block(ctx, body.JID, body.On)
		case "group_create":
			var body struct {
				Name         string   `json:"name"`
				Participants []string `json:"participants"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_create", Why: err.Error()})
				continue
			}
			go sess.groupCreate(ctx, body.Name, body.Participants)
		case "group_members":
			var body struct {
				JID          string   `json:"jid"`
				Action       string   `json:"action"`
				Participants []string `json:"participants"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_members", Why: err.Error()})
				continue
			}
			go sess.groupMembers(ctx, body.JID, body.Action, body.Participants)
		case "group_leave":
			var body struct {
				JID string `json:"jid"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_leave", Why: err.Error()})
				continue
			}
			go sess.groupLeave(ctx, body.JID)
		case "group_invite":
			var body struct {
				JID   string `json:"jid"`
				Reset bool   `json:"reset"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_invite", Why: err.Error()})
				continue
			}
			go sess.groupInvite(ctx, body.JID, body.Reset)
		case "revoke_message":
			var body struct {
				JID string `json:"jid"`
				ID  string `json:"id"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "revoke_message", Why: err.Error()})
				continue
			}
			go sess.revokeMessage(ctx, body.JID, body.ID)
		case "edit_message":
			var body struct {
				JID  string `json:"jid"`
				ID   string `json:"id"`
				Text string `json:"text"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "edit_message", Why: err.Error()})
				continue
			}
			go sess.editMessage(ctx, body.JID, body.ID, body.Text)
		case "presence_subscribe":
			var body struct {
				JID string `json:"jid"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "presence_subscribe", Why: err.Error()})
				continue
			}
			go sess.presenceSubscribe(ctx, body.JID)
		case "mark_read":
			var body struct {
				JID    string   `json:"jid"`
				Ids    []string `json:"ids"`
				Sender string   `json:"sender"`
				TS     int64    `json:"ts"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "mark_read", Why: err.Error()})
				continue
			}
			go sess.markRead(ctx, body.JID, body.Ids, body.Sender, body.TS)
		case "profile_set":
			var body struct {
				Field string `json:"field"`
				Value string `json:"value"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "profile_set", Why: err.Error()})
				continue
			}
			go sess.profileSet(ctx, body.Field, body.Value)
		case "disappearing":
			var body struct {
				JID  string `json:"jid"`
				Secs int64  `json:"secs"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "disappearing", Why: err.Error()})
				continue
			}
			go sess.disappearing(ctx, body.JID, body.Secs)
		case "label_edit":
			var body struct {
				ID      string `json:"id"`
				Name    string `json:"name"`
				Color   int32  `json:"color"`
				Deleted bool   `json:"deleted"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "label_edit", Why: err.Error()})
				continue
			}
			go sess.labelEdit(ctx, body.ID, body.Name, body.Color, body.Deleted)
		case "profile_get":
			go sess.profileGet(ctx)
		case "mark_played":
			var body struct {
				JID    string `json:"jid"`
				ID     string `json:"id"`
				Sender string `json:"sender"`
				TS     int64  `json:"ts"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "mark_played", Why: err.Error()})
				continue
			}
			go sess.markPlayed(ctx, body.JID, body.ID, body.Sender, body.TS)
		case "typing":
			var body struct {
				JID   string `json:"jid"`
				State string `json:"state"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "typing", Why: err.Error()})
				continue
			}
			go sess.typing(ctx, body.JID, body.State)
		case "poll_vote":
			var body struct {
				JID     string   `json:"jid"`
				ID      string   `json:"id"`
				Sender  string   `json:"sender"`
				TS      int64    `json:"ts"`
				FromMe  bool     `json:"from_me"`
				Options []string `json:"options"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "poll_vote", Why: err.Error()})
				continue
			}
			go sess.pollVote(ctx, body.JID, body.ID, body.Sender, body.TS, body.FromMe, body.Options)
		case "react_message":
			var body struct {
				JID   string `json:"jid"`
				ID    string `json:"id"`
				Emoji string `json:"emoji"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "react_message", Why: err.Error()})
				continue
			}
			go sess.reactMessage(ctx, body.JID, body.ID, body.Emoji)
		case "chat_flag":
			var body struct {
				JID   string `json:"jid"`
				What  string `json:"what"`
				On    bool   `json:"on"`
				Until int64  `json:"until"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "chat_flag", Why: err.Error()})
				continue
			}
			go sess.setChatFlag(ctx, body.JID, body.What, body.On, body.Until)
		case "group_requests":
			var body struct {
				JID string `json:"jid"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_requests", Why: err.Error()})
				continue
			}
			go sess.groupRequests(ctx, body.JID)
		case "group_request":
			var body struct {
				JID         string `json:"jid"`
				Participant string `json:"participant"`
				Approve     bool   `json:"approve"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_request", Why: err.Error()})
				continue
			}
			go sess.groupRequest(ctx, body.JID, body.Participant, body.Approve)
		case "group_set":
			var body struct {
				JID   string `json:"jid"`
				Field string `json:"field"`
				Value string `json:"value"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_set", Why: err.Error()})
				continue
			}
			go sess.groupSet(ctx, body.JID, body.Field, body.Value)
		case "channel_create":
			var body struct {
				Name        string `json:"name"`
				Description string `json:"description"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "channel_create", Why: err.Error()})
				continue
			}
			go sess.channelCreate(ctx, body.Name, body.Description)
		case "channels":
			go sess.channels(ctx)
		case "channel_info":
			var body struct {
				ID string `json:"id"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "channel_info", Why: err.Error()})
				continue
			}
			go sess.channelInfo(ctx, body.ID)
		case "status_privacy":
			go sess.statusPrivacy(ctx)
		case "privacy_set":
			var body struct {
				Field string `json:"field"`
				Value string `json:"value"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "privacy_set", Why: err.Error()})
				continue
			}
			go sess.privacySet(ctx, body.Field, body.Value)
		case "privacy_get":
			go sess.privacyInfo(ctx)
		case "group_info":
			var body struct {
				JID string `json:"jid"`
			}
			if err := json.Unmarshal([]byte(line), &body); err != nil {
				outw.send(Frame{T: "error", What: "group_info", Why: err.Error()})
				continue
			}
			go sess.groupInfo(ctx, body.JID)
		case "logout":
			sess.logout(ctx)
		case "shutdown":
			outw.send(Frame{T: "bye"})
			sess.close()
			return
		default:
			outw.send(Frame{T: "unsupported", What: req.T, Why: "the sidecar does not know that frame"})
		}
	}

	sess.close()
}

// openSession opens the whatsmeow store and builds the client over it. The
// store is the sidecar's whole reason to exist: the device, its identity keys
// and its session keys live here and nowhere else.
//
// The driver is modernc.org/sqlite, which is pure Go: there is no C toolchain
// on this machine, and cgo would make the sidecar a build problem forever.
func openSession(ctx context.Context, dbPath string, out *writer) (*session, error) {
	dsn := "file:" + filepath.ToSlash(dbPath) +
		"?_pragma=foreign_keys(1)&_pragma=journal_mode(WAL)&_pragma=busy_timeout(5000)"
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		return nil, err
	}
	container := sqlstore.NewWithDB(db, "sqlite3", waLog.Noop)
	if err := container.Upgrade(ctx); err != nil {
		return nil, fmt.Errorf("upgrade store: %w", err)
	}
	// NewDevice returns a fresh device on an empty store, and the stored one on
	// a store that has been paired before.
	client := whatsmeow.NewClient(container.NewDevice(), waLog.Noop)
	return newSession(client, out), nil
}
