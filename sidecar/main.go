// Command joney-sidecar holds the WhatsApp session and nothing else.
//
// It owns exactly two things: the whatsmeow client, and the device and key
// store that client needs. It has no message store, no chat model, no
// formatting and no opinions. Everything it learns leaves as a frame on
// stdout; everything it is asked to do arrives as a frame on stdin.
//
// The frames are newline-delimited JSON. docs/sidecar.md lists them.
package main

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/store/sqlstore"
	waLog "go.mau.fi/whatsmeow/util/log"

	_ "modernc.org/sqlite"
)

func main() {
	dataDir := flag.String("data", "", "directory holding the session database")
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

	out := &writer{enc: json.NewEncoder(os.Stdout)}

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	sess, err := openSession(ctx, dbPath, out)
	if err != nil {
		out.send(Frame{T: "error", What: "open_store", Why: err.Error()})
		os.Exit(1)
	}

	out.send(Frame{T: "ready", Store: dbPath, Paired: sess.paired(), Me: sess.me()})

	go sess.run(ctx)

	// stdin: one JSON frame per line. EOF means the parent went away, and the
	// session must not outlive it.
	scanner := bufio.NewScanner(os.Stdin)
	scanner.Buffer(make([]byte, 0, 64*1024), 8*1024*1024)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			continue
		}
		var in struct {
			T string `json:"t"`
		}
		if err := json.Unmarshal([]byte(line), &in); err != nil {
			out.send(Frame{T: "error", What: "bad_frame", Why: err.Error()})
			continue
		}
		switch in.T {
		case "pair_start":
			go sess.pair(ctx)
		case "state":
			sess.reportState()
		case "list_chats":
			sess.listChats()
		case "logout":
			sess.logout(ctx)
		case "shutdown":
			out.send(Frame{T: "bye"})
			sess.close()
			return
		default:
			out.send(Frame{T: "unsupported", What: in.T, Why: "the sidecar does not know that frame"})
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
	// NewDevice returns a fresh device on an empty store, and the stored one
	// on a store that has been paired before.
	client := whatsmeow.NewClient(container.NewDevice(), waLog.Noop)
	return newSession(client, out), nil
}
