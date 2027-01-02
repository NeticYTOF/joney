package main

import (
	"context"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/proto/waE2E"
	"go.mau.fi/whatsmeow/types"
	"go.mau.fi/whatsmeow/types/events"
	"google.golang.org/protobuf/proto"
)

// Frame is one line of the sidecar protocol, in either direction. One struct
// for both directions keeps the wire honest: a field that is empty is absent.
type Frame struct {
	T         string `json:"t"`
	Code      string `json:"code,omitempty"`
	Timeout   int    `json:"timeout,omitempty"`
	JID       string `json:"jid,omitempty"`
	PushName  string `json:"pushname,omitempty"`
	Paired    bool   `json:"paired,omitempty"`
	Unavailable bool `json:"unavailable,omitempty"`
	Me        string `json:"me,omitempty"`
	Store     string `json:"store,omitempty"`
	Chats     []Chat `json:"chats,omitempty"`
	Connected bool   `json:"connected"`
	LoggedIn  bool   `json:"logged_in"`
	What      string `json:"what,omitempty"`
	Why       string `json:"why,omitempty"`
	ClientID  string `json:"client_id,omitempty"`
	Chat      string `json:"chat,omitempty"`
	From      string `json:"from,omitempty"`
	FromMe    bool   `json:"from_me,omitempty"`
	Text      string `json:"text,omitempty"`
	Ids       []string `json:"ids,omitempty"`
	Unread    int      `json:"unread,omitempty"`
	Name      string   `json:"name,omitempty"`
	Kind      string   `json:"kind,omitempty"`
	Mime      string   `json:"mime,omitempty"`
	Caption   string   `json:"caption,omitempty"`
	Size      int64    `json:"size,omitempty"`
	Path      string   `json:"path,omitempty"`
	ID        string `json:"id,omitempty"`
	TS        int64  `json:"ts,omitempty"`
}

// Chat is the little the sidecar knows about a conversation: an id, a name and
// a sort key. The backend owns everything else.
type Chat struct {
	JID    string `json:"jid"`
	Name   string `json:"name,omitempty"`
	Unread int    `json:"unread,omitempty"`
	LastTS int64  `json:"last_ts,omitempty"`
}

type session struct {
	client  *whatsmeow.Client
	out     *writer
	mu      sync.Mutex
	chats   map[string]Chat
	// The protos of recent messages that carried media, so a download can
	// happen when someone asks for one. Bounded: the sidecar is not a store, and
	// these are dropped oldest-first once the cap is reached.
	media      map[string]*waE2E.Message
	mediaOrder []string
	started    bool
}

func newSession(client *whatsmeow.Client, out *writer) *session {
	s := &session{
		client: client,
		out:    out,
		chats:  map[string]Chat{},
		media:  map[string]*waE2E.Message{},
	}
	client.AddEventHandler(s.handle)
	return s
}

func (s *session) paired() bool { return s.client.Store.ID != nil }

func (s *session) me() string {
	if s.client.Store.ID == nil {
		return ""
	}
	return s.client.Store.ID.String()
}

func (s *session) close() { s.client.Disconnect() }

// reportState answers a state request with what the session actually is, not
// what it was when the process started.
func (s *session) reportState() {
	s.out.send(Frame{
		T:         "state",
		Connected: s.client.IsConnected(),
		LoggedIn:  s.paired(),
		Me:        s.me(),
	})
}

// run keeps the session connected for as long as the process lives. A paired
// device reconnects on its own; an unpaired one waits for pair_start.
func (s *session) run(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "state", Connected: false, LoggedIn: false})
		return
	}
	// A connect that fails is retried, not given up on. The common failure is a machine that
	// booted before its network came up, and the old code said so once and returned: the
	// process stayed alive, so nothing restarted it, and the account read as disconnected
	// until joney itself was restarted.
	wait := 2 * time.Second
	for {
		if err := s.client.Connect(); err == nil {
			break
		} else {
			if ctx.Err() != nil {
				return
			}
			s.out.send(Frame{T: "error", What: "connect", Why: err.Error()})
		}
		if !s.paired() {
			// The store lost its device while we were failing, which is what an unlink looks
			// like. There is nothing left to connect with, so this stops instead of retrying.
			s.out.send(Frame{T: "state", Connected: false, LoggedIn: false})
			return
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
		if wait < 30*time.Second {
			wait *= 2
		}
	}
	<-ctx.Done()
	s.client.Disconnect()
}

// pair starts the QR flow. Every code is a fresh one; the phone scans the one
// on screen. Nothing here needs the phone until it is scanned.
func (s *session) pair(ctx context.Context) {
	s.mu.Lock()
	if s.started {
		s.mu.Unlock()
		s.out.send(Frame{T: "error", What: "pair_start", Why: "pairing is already running"})
		return
	}
	s.mu.Unlock()

	if s.paired() {
		s.out.send(Frame{T: "error", What: "pair_start", Why: "this store is already paired; log out first"})
		return
	}

	// Claimed only now, and released on every way out. Set before the paired check
	// and never cleared, it refused every later attempt: a failed pairing, an
	// expired code or an already-paired store left it set for the life of the
	// process, and only a restart could pair again.
	s.mu.Lock()
	s.started = true
	s.mu.Unlock()
	defer func() {
		s.mu.Lock()
		s.started = false
		s.mu.Unlock()
	}()

	qr, err := s.client.GetQRChannel(ctx)
	if err != nil {
		s.out.send(Frame{T: "error", What: "qr_channel", Why: err.Error()})
		return
	}
	if err := s.client.Connect(); err != nil {
		s.out.send(Frame{T: "error", What: "connect", Why: err.Error()})
		return
	}
	for item := range qr {
		switch item.Event {
		case "code":
			s.out.send(Frame{T: "qr", Code: item.Code, Timeout: int(item.Timeout / time.Second)})
		case "success":
			s.out.send(Frame{T: "pair", JID: s.me()})
		default:
			s.out.send(Frame{T: "error", What: "pairing", Why: item.Event})
		}
	}
}

// sendText sends one text message and reports the id WhatsApp gave it.
//
// The frame carries the backend's client_id straight back, so the optimistic
// row the UI already drew can be reconciled without guessing which send this
// answers. Nothing is invented on failure: the error frame carries WhatsApp's
// own words.
// normaliseJID accepts a bare phone number as well as a full JID, because a
// chat list row and a typed number are both reasonable things to pass.
func normaliseJID(to string) string {
	to = strings.TrimSpace(to)
	if to == "" {
		return to
	}
	if strings.Contains(to, "@") {
		return to
	}
	return to + "@s.whatsapp.net"
}

func (s *session) sendText(ctx context.Context, to, text, clientID string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "send_text", Why: why, ClientID: clientID})
	}
	if !s.paired() {
		fail("this store is not paired, so there is nothing to send from")
		return
	}
	if strings.TrimSpace(text) == "" {
		fail("the text is empty")
		return
	}
	jid, err := types.ParseJID(normaliseJID(to))
	if err != nil {
		fail("that is not a JID: " + err.Error())
		return
	}
	resp, err := s.client.SendMessage(ctx, jid, &waE2E.Message{Conversation: proto.String(text)})
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{
		T:        "sent",
		ClientID: clientID,
		ID:       resp.ID,
		JID:      jid.String(),
		TS:       resp.Timestamp.UnixMilli(),
	})
}

// sendMedia sends one file: upload it, then send the message that points at it.
//
// The kind decides which message WhatsApp gets. An unknown kind is refused
// rather than guessed at, because a video sent as a document arrives as a file
// nobody can play.
func (s *session) sendMedia(ctx context.Context, to, path, kind, caption, clientID string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "send_media", Why: why, ClientID: clientID})
	}
	if !s.paired() {
		fail("this store is not paired, so there is nothing to send from")
		return
	}
	jid, err := types.ParseJID(normaliseJID(to))
	if err != nil {
		fail("that is not a JID: " + err.Error())
		return
	}
	data, err := os.ReadFile(path)
	if err != nil {
		fail("could not read the file: " + err.Error())
		return
	}
	if len(data) == 0 {
		fail("the file is empty")
		return
	}
	var mediaType whatsmeow.MediaType
	switch kind {
	case "image":
		mediaType = whatsmeow.MediaImage
	case "video", "gif":
		mediaType = whatsmeow.MediaVideo
	case "audio", "voice":
		mediaType = whatsmeow.MediaAudio
	case "document":
		mediaType = whatsmeow.MediaDocument
	default:
		fail("that kind of file is not sent by this sidecar: " + kind)
		return
	}
	up, err := s.client.Upload(ctx, data, mediaType)
	if err != nil {
		fail("upload failed: " + err.Error())
		return
	}
	mime := http.DetectContentType(data)
	message := &waE2E.Message{}
	switch kind {
	case "image":
		message.ImageMessage = &waE2E.ImageMessage{
			Caption:       proto.String(caption),
			Mimetype:      proto.String(mime),
			URL:           proto.String(up.URL),
			DirectPath:    proto.String(up.DirectPath),
			MediaKey:      up.MediaKey,
			FileSHA256:    up.FileSHA256,
			FileEncSHA256: up.FileEncSHA256,
			FileLength:    proto.Uint64(up.FileLength),
		}
	case "video", "gif":
		message.VideoMessage = &waE2E.VideoMessage{
			Caption:       proto.String(caption),
			Mimetype:      proto.String(mime),
			URL:           proto.String(up.URL),
			DirectPath:    proto.String(up.DirectPath),
			MediaKey:      up.MediaKey,
			FileSHA256:    up.FileSHA256,
			FileEncSHA256: up.FileEncSHA256,
			FileLength:    proto.Uint64(up.FileLength),
		}
	case "audio", "voice":
		message.AudioMessage = &waE2E.AudioMessage{
			Mimetype:      proto.String(mime),
			URL:           proto.String(up.URL),
			DirectPath:    proto.String(up.DirectPath),
			MediaKey:      up.MediaKey,
			FileSHA256:    up.FileSHA256,
			FileEncSHA256: up.FileEncSHA256,
			FileLength:    proto.Uint64(up.FileLength),
			PTT:           proto.Bool(kind == "voice"),
		}
	case "document":
		message.DocumentMessage = &waE2E.DocumentMessage{
			FileName:      proto.String(filepath.Base(path)),
			Caption:       proto.String(caption),
			Mimetype:      proto.String(mime),
			URL:           proto.String(up.URL),
			DirectPath:    proto.String(up.DirectPath),
			MediaKey:      up.MediaKey,
			FileSHA256:    up.FileSHA256,
			FileEncSHA256: up.FileEncSHA256,
			FileLength:    proto.Uint64(up.FileLength),
		}
	}
	resp, err := s.client.SendMessage(ctx, jid, message)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "sent", ClientID: clientID, ID: resp.ID, JID: jid.String(), TS: resp.Timestamp.UnixMilli()})
}

// downloadable picks the part of a message that carries the media. whatsmeow
// wants the specific sub-message, not the wrapper, and each kind has its own.
func downloadable(msg *waE2E.Message) whatsmeow.DownloadableMessage {
	switch {
	case msg.GetImageMessage() != nil:
		return msg.GetImageMessage()
	case msg.GetVideoMessage() != nil:
		return msg.GetVideoMessage()
	case msg.GetAudioMessage() != nil:
		return msg.GetAudioMessage()
	case msg.GetDocumentMessage() != nil:
		return msg.GetDocumentMessage()
	case msg.GetStickerMessage() != nil:
		return msg.GetStickerMessage()
	}
	return nil
}

// downloadMedia fetches one message's bytes, when someone asks for them, and
// writes them to a file. The bytes never travel down the pipe.
func (s *session) downloadMedia(ctx context.Context, chat, id string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "download_media", Why: why, Chat: chat, ID: id})
	}
	s.mu.Lock()
	msg, ok := s.media[id]
	s.mu.Unlock()
	if !ok {
		fail("that message's media is not held any more; only the last " + fmt.Sprint(mediaCap) + " are")
		return
	}
	dl := downloadable(msg)
	if dl == nil {
		fail("that message has no media to download")
		return
	}
	data, err := s.client.Download(ctx, dl)
	if err != nil {
		fail(err.Error())
		return
	}
	// A message id arrives from the wire, and on Windows a backslash or a `..` in one walks
	// out of the directory: `joney-..\..\x` resolves two levels up. Only letters, digits, a
	// dash and an underscore survive; the id only has to stay unique, and the backend reads
	// the path out of the frame rather than guessing it.
	safe := strings.Map(func(r rune) rune {
		switch {
		case r >= 'a' && r <= 'z', r >= 'A' && r <= 'Z', r >= '0' && r <= '9', r == '-', r == '_':
			return r
		}
		return '_'
	}, id)
	dir := os.TempDir()
	path := filepath.Join(dir, "joney-"+safe)
	if err := os.WriteFile(path, data, 0o600); err != nil {
		fail("could not write the file: " + err.Error())
		return
	}
	s.out.send(Frame{T: "media_file", Chat: chat, ID: id, Path: path, Size: int64(len(data))})
}

func (s *session) logout(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "logout", Why: "this store is not paired"})
		return
	}
	if err := s.client.Logout(ctx); err != nil {
		s.out.send(Frame{T: "error", What: "logout", Why: err.Error()})
		return
	}
	// The conversations belonged to the session that just ended. Left standing, the
	// next list_chats answers with them, because it only refuses when the list is
	// empty - and the backend draws chats for an account that is not linked.
	s.mu.Lock()
	s.chats = map[string]Chat{}
	s.mu.Unlock()
	s.out.send(Frame{T: "state", Connected: false, LoggedIn: false})
}

// listChats answers from what the session has actually been told: the history
// sync WhatsApp pushes after pairing. An empty answer is the truth, not a
// placeholder, so it says why instead of returning a bare empty list.
func (s *session) listChats() {
	s.mu.Lock()
	chats := make([]Chat, 0, len(s.chats))
	for _, c := range s.chats {
		chats = append(chats, c)
	}
	s.mu.Unlock()
	if len(chats) == 0 {
		why := "no history sync has arrived yet"
		if !s.paired() {
			why = "this store is not paired, so there is no chat list to give"
		}
		s.out.send(Frame{T: "unsupported", What: "list_chats", Why: why})
		return
	}
	sort.Slice(chats, func(i, j int) bool { return chats[i].LastTS > chats[j].LastTS })
	s.out.send(Frame{T: "chats", Chats: chats})
}

// emitMessage reports one incoming message. The sidecar does not store it and
// does not format it: it says what arrived, and the backend decides what that
// means.
// mediaCap is how many recent media messages are kept for download. Small on
// purpose: it exists so a tap can fetch, not so the sidecar can serve history.
const mediaCap = 64

// rememberMedia keeps a media message's proto so it can be downloaded later,
// dropping the oldest once the cap is reached.
func (s *session) rememberMedia(id string, msg *waE2E.Message) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.media[id]; !ok {
		s.mediaOrder = append(s.mediaOrder, id)
	}
	s.media[id] = msg
	for len(s.mediaOrder) > mediaCap {
		oldest := s.mediaOrder[0]
		s.mediaOrder = s.mediaOrder[1:]
		delete(s.media, oldest)
	}
}

// describeMedia says what a message's media is, without fetching a byte of it.
func describeMedia(msg *waE2E.Message) (kind, mime, caption string, size uint64, ok bool) {
	switch {
	case msg.GetImageMessage() != nil:
		m := msg.GetImageMessage()
		return "image", m.GetMimetype(), m.GetCaption(), m.GetFileLength(), true
	case msg.GetVideoMessage() != nil:
		m := msg.GetVideoMessage()
		return "video", m.GetMimetype(), m.GetCaption(), m.GetFileLength(), true
	case msg.GetAudioMessage() != nil:
		m := msg.GetAudioMessage()
		kind := "audio"
		if m.GetPTT() {
			kind = "voice"
		}
		return kind, m.GetMimetype(), "", m.GetFileLength(), true
	case msg.GetDocumentMessage() != nil:
		m := msg.GetDocumentMessage()
		return "document", m.GetMimetype(), m.GetCaption(), m.GetFileLength(), true
	case msg.GetStickerMessage() != nil:
		m := msg.GetStickerMessage()
		return "sticker", m.GetMimetype(), "", m.GetFileLength(), true
	}
	return "", "", "", 0, false
}

func (s *session) emitMessage(v *events.Message) {
	text := v.Message.GetConversation()
	if text == "" {
		if ext := v.Message.GetExtendedTextMessage(); ext != nil {
			text = ext.GetText()
		}
	}
	kind, mime, caption, size, ok := describeMedia(v.Message)
	if text == "" && ok {
		// The caption is the words of the message, and it is the only copy of them: the
		// media frame carries it too, but the backend stores a message's body and does not
		// read that field - the bridge path has always put the caption in the text. Without
		// this, a photo sent with a line under it arrived with nothing written.
		text = caption
	}
	s.out.send(Frame{
		T:        "message",
		Chat:     v.Info.Chat.String(),
		ID:       v.Info.ID,
		From:     v.Info.Sender.String(),
		FromMe:   v.Info.IsFromMe,
		Text:     text,
		TS:       v.Info.Timestamp.UnixMilli(),
		PushName: v.Info.PushName,
	})
	// The descriptor comes after the message, because the backend writes the
	// media onto a row that has to exist already.
	if ok {
		s.rememberMedia(v.Info.ID, v.Message)
		s.out.send(Frame{
			T:       "media",
			Chat:    v.Info.Chat.String(),
			ID:      v.Info.ID,
			Kind:    kind,
			Mime:    mime,
			Caption: caption,
			Size:    int64(size),
			TS:      v.Info.Timestamp.UnixMilli(),
		})
	}
}

// emitUndecryptable says a message arrived that this device could not read.
//
// Without it the message simply does not exist here: it is on the phone, it will
// never appear in joney, and nothing distinguishes that from no message having
// arrived at all. IsUnavailable is the other half - the sender never sent a
// ciphertext to this device, which is a different thing from one that would not
// open, and a person can act on the difference.
func (s *session) emitUndecryptable(v *events.UndecryptableMessage) {
	s.out.send(Frame{
		T:           "undecryptable",
		Chat:        v.Info.Chat.String(),
		ID:          v.Info.ID,
		From:        v.Info.Sender.String(),
		TS:          v.Info.Timestamp.UnixMilli(),
		Unavailable: v.IsUnavailable,
	})
}

// emitReceipt reports that WhatsApp told us a message was delivered, read or
// played. It names the messages; the backend decides what a tick looks like.
func (s *session) emitReceipt(v *events.Receipt) {
	kind := "delivered"
	switch v.Type {
	case types.ReceiptTypeRead, types.ReceiptTypeReadSelf:
		kind = "read"
	case types.ReceiptTypePlayed:
		kind = "played"
	}
	s.out.send(Frame{
		T:    "receipt",
		Chat: v.Chat.String(),
		From: v.Sender.String(),
		Ids:  v.MessageIDs,
		Kind: kind,
		TS:   v.Timestamp.UnixMilli(),
	})
}

// streamHistory reports a history sync conversation by conversation, and each
// conversation's messages oldest first, which is the order a sync arrives in
// backwards. It never holds the whole sync: one conversation's slice is all that
// is in memory at a time, and each message leaves as soon as it is read.
func (s *session) streamHistory(v *events.HistorySync) {
	if v.Data == nil {
		return
	}
	for _, c := range v.Data.GetConversations() {
		jid := c.GetID()
		if jid == "" {
			continue
		}
		s.mu.Lock()
		s.chats[jid] = Chat{
			JID:    jid,
			Name:   c.GetName(),
			Unread: int(c.GetUnreadCount()),
			LastTS: int64(c.GetLastMsgTimestamp()) * 1000,
		}
		s.mu.Unlock()

		s.out.send(Frame{
			T:      "conversation",
			Chat:   jid,
			Name:   c.GetName(),
			Unread: int(c.GetUnreadCount()),
			TS:     int64(c.GetLastMsgTimestamp()) * 1000,
		})

		messages := c.GetMessages()
		for i := len(messages) - 1; i >= 0; i-- {
			info := messages[i].GetMessage()
			if info == nil {
				continue
			}
			key := info.GetKey()
			body := info.GetMessage()
			text := body.GetConversation()
			if text == "" {
				text = body.GetExtendedTextMessage().GetText()
			}
			from := key.GetParticipant()
			if from == "" {
				from = key.GetRemoteJID()
			}
			// The sync's own timestamps are seconds - whatsmeow turns the same field into a
			// time with time.Unix(ts, 0) - and every other frame here carries milliseconds.
			// Sent straight through, the first thing a newly paired account saw was its whole
			// history dated 1970 and sorted below the last live message.
			s.out.send(Frame{
				T:      "history_message",
				Chat:   jid,
				ID:     key.GetID(),
				From:   from,
				FromMe: key.GetFromMe(),
				Text:   text,
				TS:     int64(info.GetMessageTimestamp()) * 1000,
			})
		}
	}
	// The sync's own push names are what people call themselves. The address
	// book is what the owner calls them, and that is what a chat list should
	// show, so it is asked for separately and sent after the conversations.
	s.emitContacts()

	s.mu.Lock()
	known := len(s.chats)
	s.mu.Unlock()
	fmt.Fprintf(os.Stderr, "joney-sidecar: history sync streamed, %d conversations known\n", known)
}

// emitContacts reports the names in the phone's address book, falling back to
// the push name for people who are not in it.
//
// whatsmeow keeps these in its own store, filled from the contacts app state, so
// this reads them rather than inventing a name from a jid.
func (s *session) emitContacts() {
	contacts, err := s.client.Store.Contacts.GetAllContacts(context.Background())
	if err != nil {
		s.out.send(Frame{T: "error", What: "contacts", Why: err.Error()})
		return
	}
	sent := 0
	for jid, info := range contacts {
		name := info.FullName
		if name == "" {
			name = info.FirstName
		}
		if name == "" {
			name = info.BusinessName
		}
		if name == "" {
			name = info.PushName
		}
		if name == "" {
			continue
		}
		s.out.send(Frame{T: "contact", JID: jid.String(), Name: name})
		sent++
	}
	fmt.Fprintf(os.Stderr, "joney-sidecar: %d contacts sent\n", sent)
}

func (s *session) handle(evt any) {
	switch v := evt.(type) {
	case *events.UndecryptableMessage:
		s.emitUndecryptable(v)
	case *events.Connected:
		s.out.send(Frame{T: "state", Connected: true, LoggedIn: s.paired(), Me: s.me()})
	case *events.Disconnected:
		s.out.send(Frame{T: "state", Connected: false, LoggedIn: s.paired(), Me: s.me()})
	case *events.LoggedOut:
		// The phone unlinked this device. whatsmeow deletes the stored device before this
		// arrives, so the account already reads as unpaired - but the conversations were left
		// standing, and list_chats answers with them for an account that is not linked. That
		// is the same reason logout clears them.
		s.mu.Lock()
		s.chats = map[string]Chat{}
		s.mu.Unlock()
		s.out.send(Frame{T: "state", Connected: false, LoggedIn: false})
	case *events.Message:
		s.emitMessage(v)
	case *events.Receipt:
		s.emitReceipt(v)
	case *events.HistorySync:
		s.streamHistory(v)
	}
}

