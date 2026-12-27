package main

import (
	"context"
	"fmt"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"go.mau.fi/whatsmeow"
	"go.mau.fi/whatsmeow/appstate"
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
	// The emoji on a reaction.
	Emoji string `json:"emoji,omitempty"`
	// A tile: the small RGB grid a chat row draws instead of the image itself.
	Width  int     `json:"width,omitempty"`
	Height int     `json:"height,omitempty"`
	RGB    []uint8 `json:"rgb,omitempty"`
	ID        string `json:"id,omitempty"`
	// A label's colour, as WhatsApp numbers it, and whether the edit took the
	// label away rather than made it.
	Color   int32 `json:"color,omitempty"`
	Deleted bool  `json:"deleted,omitempty"`
	// Whether a chat is archived. A pointer, because false is an answer:
	// unarchiving has to travel too, and omitempty would drop it.
	Archived *bool `json:"archived,omitempty"`
	// Whether a whole chat was marked read. A pointer for the same reason:
	// marking a chat unread has to travel, and that is a false.
	Read *bool `json:"read,omitempty"`
	// A group's disappearing-message timer, in seconds. Zero is off.
	Disappearing int64 `json:"disappearing,omitempty"`
	TS        int64  `json:"ts,omitempty"`
	// A group, as the group itself describes it.
	Subject string `json:"subject,omitempty"`
	// A group's invite link, or the new one after a reset.
	Link string `json:"link,omitempty"`
	// A group's own rules: who may change it, who may post, whether joining
	// needs approval, and who may add people.
	Locked         bool   `json:"locked,omitempty"`
	Announce       bool   `json:"announce,omitempty"`
	JoinApproval   bool   `json:"join_approval,omitempty"`
	MemberAddMode  string `json:"member_add_mode,omitempty"`
	// What the group says it is for. Absent when it says nothing.
	Topic string `json:"topic,omitempty"`
	Participants []Participant `json:"participants,omitempty"`
	// The account's privacy settings, in WhatsApp's own words.
	Privacy *Privacy `json:"privacy,omitempty"`
	// A channel, as the channel describes itself.
	Channel *ChannelInfo `json:"channel,omitempty"`
	// The channels this account follows.
	Channels []ChannelInfo `json:"channels,omitempty"`
	// The posts a channel backfill found, oldest first as the server sent them.
	Posts []ChannelPost `json:"posts,omitempty"`
	// What a follow or mute was set to.
	On bool `json:"on,omitempty"`
	// A status the server accepted.
	StatusPosted bool `json:"status_posted,omitempty"`
	// A group this account is no longer in.
	GroupLeft bool `json:"group_left,omitempty"`
	// The timer this chat's messages disappear on, as the server took it.
	Seconds int64 `json:"seconds,omitempty"`
	// What this account says about itself: its about text and how many devices
	// are linked to it. The push name travels in the frame's own field.
	About   string `json:"about,omitempty"`
	Devices int    `json:"devices,omitempty"`
	// Who the account's statuses go to.
	StatusRule    string `json:"status_rule,omitempty"`
	StatusListed  int    `json:"status_listed,omitempty"`
	StatusDefault bool   `json:"status_default,omitempty"`
}

// ChannelInfo is what a channel says about itself: its name, what it is for, how
// many people follow it, and whether WhatsApp has verified it. Subscribers is
// what the server reports; it is not a number this client keeps.
type ChannelInfo struct {
	JID         string `json:"jid"`
	Name        string `json:"name,omitempty"`
	Description string `json:"description,omitempty"`
	Subscribers int    `json:"subscribers,omitempty"`
	Verified    bool   `json:"verified,omitempty"`
	Invite      string `json:"invite,omitempty"`
	// Muted is the account's own mute state for this channel. It is absent when
	// the server did not send viewer metadata, because false would then be a
	// claim about the account rather than a fact.
	Muted *bool `json:"muted,omitempty"`
}

// ChannelPost is one post of a channel, reduced to what the backend stores: an
// id to key it by, the text, and when it was posted. Media on a post is not
// carried here; the card and the thread read the channel's own frames for that.
type ChannelPost struct {
	ID   string `json:"id"`
	Text string `json:"text,omitempty"`
	TS   int64  `json:"ts,omitempty"`
}

// Privacy is the account's own privacy settings, kept in the transport's words
// ("all", "contacts", "contact_blacklist") rather than mapped to names of our
// own: a wrong mapping silently sets the wrong thing, which is the one mistake
// this screen must not make.
type Privacy struct {
	LastSeen     string `json:"last_seen"`
	ProfilePhoto string `json:"profile_photo"`
	Status       string `json:"status"`
	ReadReceipts string `json:"read_receipts"`
	GroupAdd     string `json:"group_add"`
}

// Participant is one member of a group. Admin covers both admin and super
// admin: what the UI draws is a mark next to a name, not a hierarchy.
type Participant struct {
	JID   string `json:"jid"`
	Admin bool   `json:"admin,omitempty"`
}

// Chat is the little the sidecar knows about a conversation: an id, a name and
// a sort key. The backend owns everything else.
type Chat struct {
	JID    string `json:"jid"`
	Name   string `json:"name,omitempty"`
	Unread int    `json:"unread,omitempty"`
	LastTS int64  `json:"last_ts,omitempty"`
	Archived bool `json:"archived,omitempty"`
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
	if err := s.client.Connect(); err != nil {
		s.out.send(Frame{T: "error", What: "connect", Why: err.Error()})
		return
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
	s.started = true
	s.mu.Unlock()

	if s.paired() {
		s.out.send(Frame{T: "error", What: "pair_start", Why: "this store is already paired; log out first"})
		return
	}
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

func (s *session) sendText(ctx context.Context, to, text, replyTo, replySender, replyText string, forwarded bool, clientID string) {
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
	// A quote is the context info WhatsApp draws above the message: which
	// message, who sent it, and its body. The daemon's store has all three, so
	// they come along rather than being guessed here.
	// A quote and a forward are both context info, so a message with either is
	// an extended text rather than a plain one: WhatsApp draws the quote and the
	// "forwarded" mark from that.
	// `info` rather than `ctx`: ctx is this function's context.
	info := &waE2E.ContextInfo{}
	if forwarded {
		info.IsForwarded = proto.Bool(true)
	}
	if strings.TrimSpace(replyTo) != "" {
		if strings.TrimSpace(replySender) == "" {
			fail("a reply needs the sender of the message it quotes, and that message is not in this device's store")
			return
		}
		info.StanzaID = proto.String(replyTo)
		info.Participant = proto.String(replySender)
		info.QuotedMessage = &waE2E.Message{Conversation: proto.String(replyText)}
	}
	var msg *waE2E.Message
	if forwarded || strings.TrimSpace(replyTo) != "" {
		msg = &waE2E.Message{ExtendedTextMessage: &waE2E.ExtendedTextMessage{
			Text:        proto.String(text),
			ContextInfo: info,
		}}
	} else {
		msg = &waE2E.Message{Conversation: proto.String(text)}
	}
	resp, err := s.client.SendMessage(ctx, jid, msg)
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

// sendPoll creates a poll: a question, the answers to it, and how many of them
// one person may pick. WhatsApp builds the poll from those three, so the message
// is made by the library rather than by hand - a poll typed out here would be a
// message the server would not count votes for.
func (s *session) sendPoll(ctx context.Context, to, question string, options []string, maxAnswers int, clientID string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "send_poll", Why: why, ClientID: clientID})
	}
	if !s.paired() {
		fail("this store is not paired, so there is nothing to send from")
		return
	}
	if strings.TrimSpace(question) == "" {
		fail("a poll needs a question")
		return
	}
	// WhatsApp will not make a poll with fewer than two answers, so the refusal
	// happens here where it can say why instead of at the server.
	if len(options) < 2 {
		fail("a poll needs at least two answers")
		return
	}
	for _, option := range options {
		if strings.TrimSpace(option) == "" {
			fail("every answer needs some text")
			return
		}
	}
	if maxAnswers < 1 {
		maxAnswers = 1
	}
	if maxAnswers > len(options) {
		fail("one person cannot pick more answers than the poll has")
		return
	}
	jid, err := types.ParseJID(normaliseJID(to))
	if err != nil {
		fail("that is not a JID: " + err.Error())
		return
	}
	resp, err := s.client.SendMessage(ctx, jid, s.client.BuildPollCreation(question, options, maxAnswers))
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

// sendStatus posts a text status. A status is an ordinary message sent to
// status@broadcast, and whatsmeow fills the recipient list from the account's
// own status privacy, so the audience is whatever the phone already set.
//
// A photo or video status is refused rather than sent as text: a status with no
// body would be a post nobody can read.
func (s *session) sendStatus(ctx context.Context, text, background, font, path, kind, clientID string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "send_status", Why: why, ClientID: clientID})
	}
	if !s.paired() {
		fail("this store is not paired, so there is nothing to post from")
		return
	}
	if strings.TrimSpace(path) != "" {
		// A photo or video status is a media message to the broadcast list, and
		// the upload path is the one a file send already uses, so a photo status
		// and a photo message cannot disagree about what a photo is.
		if kind != "image" && kind != "video" {
			fail("a status is a photo, a video, or text")
			return
		}
		s.sendMedia(ctx, types.StatusBroadcastJID.String(), path, kind, text, false, clientID)
		return
	}
	if strings.TrimSpace(text) == "" {
		fail("a status needs some text")
		return
	}
	if strings.TrimSpace(font) != "" {
		fail("the status font is not applied yet; the text is posted in WhatsApp's default")
		return
	}
	ext := &waE2E.ExtendedTextMessage{Text: proto.String(text)}
	if colour, ok := parseArgb(background); ok {
		ext.BackgroundArgb = proto.Uint32(colour)
	}
	resp, err := s.client.SendMessage(ctx, types.StatusBroadcastJID, &waE2E.Message{
		ExtendedTextMessage: ext,
	})
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{
		T:            "status_posted",
		ClientID:     clientID,
		ID:           resp.ID,
		JID:          types.StatusBroadcastJID.String(),
		TS:           resp.Timestamp.UnixMilli(),
		StatusPosted: true,
	})
}

// parseArgb turns "#rrggbb" or "rrggbb" into the opaque colour WhatsApp's status
// editor stores, which is ARGB with a full alpha channel. An empty string means
// the default background, which is not an error; anything else that does not
// parse is refused by the caller's own sentence.
func parseArgb(value string) (uint32, bool) {
	value = strings.TrimPrefix(strings.TrimSpace(value), "#")
	if value == "" {
		return 0, false
	}
	if len(value) != 6 {
		return 0, false
	}
	rgb, err := strconv.ParseUint(value, 16, 32)
	if err != nil {
		return 0, false
	}
	return 0xFF000000 | uint32(rgb), true
}

// sendMedia sends one file: upload it, then send the message that points at it.
//
// The kind decides which message WhatsApp gets. An unknown kind is refused
// rather than guessed at, because a video sent as a document arrives as a file
// nobody can play.
func (s *session) sendMedia(ctx context.Context, to, path, kind, caption string, forwarded bool, clientID string) {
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
	if forwarded {
		mark := &waE2E.ContextInfo{IsForwarded: proto.Bool(true)}
		switch {
		case message.ImageMessage != nil:
			message.ImageMessage.ContextInfo = mark
		case message.VideoMessage != nil:
			message.VideoMessage.ContextInfo = mark
		case message.AudioMessage != nil:
			message.AudioMessage.ContextInfo = mark
		case message.DocumentMessage != nil:
			message.DocumentMessage.ContextInfo = mark
		case message.StickerMessage != nil:
			message.StickerMessage.ContextInfo = mark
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
	dir := os.TempDir()
	path := filepath.Join(dir, "joney-"+strings.ReplaceAll(id, "/", "_"))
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
	// A store that has been logged out can be paired again, and the QR flow that
	// already ran is over, so let a new one start instead of refusing it for the
	// life of the process.
	s.mu.Lock()
	s.started = false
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

// channelInfo asks the server what a channel says about itself. A jid that is
// not a channel is refused with that sentence rather than answered as an empty
// one, which would look like a channel nobody follows.
func (s *session) channelInfo(ctx context.Context, jid string) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "channel_info", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_info", Why: "that is not a jid: " + err.Error()})
		return
	}
	if parsed.Server != types.NewsletterServer {
		s.out.send(Frame{T: "unsupported", What: "channel_info", Why: "that jid is not a channel"})
		return
	}
	meta, err := s.client.GetNewsletterInfo(ctx, parsed)
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_info", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "channel", Channel: channelOf(jid, meta)})
}

// channelOf turns the server's metadata into this client's shape once, so the
// one channel card and the list of followed channels cannot disagree.
func channelOf(jid string, meta *types.NewsletterMetadata) *ChannelInfo {
	info := &ChannelInfo{
		JID:         jid,
		Name:        meta.ThreadMeta.Name.Text,
		Description: meta.ThreadMeta.Description.Text,
		Subscribers: meta.ThreadMeta.SubscriberCount,
		Verified:    meta.ThreadMeta.VerificationState == types.NewsletterVerificationStateVerified,
		Invite:      meta.ThreadMeta.InviteCode,
	}
	switch meta.ViewerMeta.Mute {
	case types.NewsletterMuteOn:
		muted := true
		info.Muted = &muted
	case types.NewsletterMuteOff:
		muted := false
		info.Muted = &muted
	}
	return info
}

// channelMessages answers the last few posts of a channel. They come back in
// the answer frame rather than as `message` frames on purpose: a backfill is a
// batch a caller asked for, and the request that asked for it is holding the
// pipe, so frames it does not expect would be dropped.
func (s *session) channelMessages(ctx context.Context, jid string, before string, count int) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "channel_messages", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_messages", Why: "that is not a jid: " + err.Error()})
		return
	}
	if parsed.Server != types.NewsletterServer {
		s.out.send(Frame{T: "unsupported", What: "channel_messages", Why: "that jid is not a channel"})
		return
	}
	params := &whatsmeow.GetNewsletterMessagesParams{Count: count}
	if before != "" {
		older, err := strconv.ParseInt(before, 10, 64)
		if err != nil {
			s.out.send(Frame{T: "error", What: "channel_messages", Why: "before must be a post id"})
			return
		}
		params.Before = types.MessageServerID(older)
	}
	list, err := s.client.GetNewsletterMessages(ctx, parsed, params)
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_messages", Why: err.Error()})
		return
	}
	posts := make([]ChannelPost, 0, len(list))
	for _, post := range list {
		text := post.Message.GetConversation()
		if text == "" {
			if ext := post.Message.GetExtendedTextMessage(); ext != nil {
				text = ext.GetText()
			}
		}
		posts = append(posts, ChannelPost{
			ID:   strconv.FormatInt(int64(post.MessageServerID), 10),
			Text: text,
			TS:   post.Timestamp.UnixMilli(),
		})
	}
	s.out.send(Frame{T: "channel_messages", ID: jid, Posts: posts})
}

// blocklist answers the numbers this account has blocked, as the server holds
// them. The hash is left empty, which asks for the whole list rather than a
// delta: this client keeps no copy to diff against.
func (s *session) blocklist(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "blocklist", Why: "this store is not paired"})
		return
	}
	list, err := s.client.GetBlocklist(ctx, "")
	if err != nil {
		s.out.send(Frame{T: "error", What: "blocklist", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "blocklist", Ids: blockedIDs(list)})
}

// block blocks or unblocks one number and answers the list the server returned,
// so a screen shows the account's state rather than what the key assumed.
func (s *session) block(ctx context.Context, jid string, on bool) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "block", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "block", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + err.Error())
		return
	}
	action := events.BlocklistChangeActionUnblock
	if on {
		action = events.BlocklistChangeActionBlock
	}
	list, err := s.client.UpdateBlocklist(ctx, parsed, action, "")
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "blocklist", Ids: blockedIDs(list), On: on})
}

// blockedIDs turns the server's blocklist into the strings the pipe carries.
func blockedIDs(list *types.Blocklist) []string {
	if list == nil {
		return nil
	}
	ids := make([]string, 0, len(list.Items))
	for _, item := range list.Items {
		// The phone number is what a person recognises; the LID is the server's
		// own id for the same account and would mean nothing on screen. An entry
		// that is no longer active is history, not a block.
		if !item.PN.IsEmpty() && item.Active {
			ids = append(ids, item.PN.String())
		}
	}
	return ids
}

// groupCreate makes a group with a name and the people in it, and answers with
// the group itself so a screen can open it. WhatsApp limits a group name to 25
// characters, so a longer one is refused here with that sentence rather than
// sent to fail as a server error nobody can act on.
func (s *session) groupCreate(ctx context.Context, name string, participants []string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_create", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_create", Why: "this store is not paired"})
		return
	}
	name = strings.TrimSpace(name)
	if name == "" {
		fail("a group needs a name")
		return
	}
	if utf8.RuneCountInString(name) > 25 {
		fail("a group name is at most 25 characters")
		return
	}
	jids := make([]types.JID, 0, len(participants))
	for _, person := range participants {
		jid, err := types.ParseJID(normaliseJID(person))
		if err != nil {
			fail("that is not a number or a jid: " + person)
			return
		}
		jids = append(jids, jid)
	}
	info, err := s.client.CreateGroup(ctx, whatsmeow.ReqCreateGroup{
		Name:         name,
		Participants: jids,
	})
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "group", JID: info.JID.String(), Subject: info.Name})
}

// groupMembers adds, removes, promotes or demotes people in a group. The action
// travels as one of four words and anything else is refused, because a typo
// here would silently do nothing or, worse, remove the wrong people.
func (s *session) groupMembers(ctx context.Context, jid, action string, participants []string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_members", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_members", Why: "this store is not paired"})
		return
	}
	group, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if group.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_members", Why: "that jid is not a group"})
		return
	}
	var change whatsmeow.ParticipantChange
	switch action {
	case "add":
		change = whatsmeow.ParticipantChangeAdd
	case "remove":
		change = whatsmeow.ParticipantChangeRemove
	case "promote":
		change = whatsmeow.ParticipantChangePromote
	case "demote":
		change = whatsmeow.ParticipantChangeDemote
	default:
		fail("that is not something this client does to a group: " + action)
		return
	}
	if len(participants) == 0 {
		fail("nobody was named")
		return
	}
	people := make([]types.JID, 0, len(participants))
	for _, person := range participants {
		parsed, err := types.ParseJID(normaliseJID(person))
		if err != nil {
			fail("that is not a number or a jid: " + person)
			return
		}
		people = append(people, parsed)
	}
	changed, err := s.client.UpdateGroupParticipants(ctx, group, people, change)
	if err != nil {
		fail(err.Error())
		return
	}
	// Answer with the group as it is now, so the card redraws from the server's
	// list of members rather than from the change that was asked for.
	out := make([]Participant, 0, len(changed))
	for _, person := range changed {
		out = append(out, Participant{JID: person.JID.String(), Admin: person.IsAdmin || person.IsSuperAdmin})
	}
	s.out.send(Frame{T: "group", JID: jid, Participants: out})
}

// groupLeave leaves a group. The chat stays on this device; the account stops
// being in it.
func (s *session) groupLeave(ctx context.Context, jid string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_leave", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_leave", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if parsed.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_leave", Why: "that jid is not a group"})
		return
	}
	if err := s.client.LeaveGroup(ctx, parsed); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "group_left", JID: jid, GroupLeft: true})
}

// groupRequests lists the people waiting to be let into a group. Only an admin
// sees any, and a linked device is given them by the server rather than keeping
// a copy.
func (s *session) groupRequests(ctx context.Context, jid string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_requests", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_requests", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if parsed.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_requests", Why: "that jid is not a group"})
		return
	}
	waiting, err := s.client.GetGroupRequestParticipants(ctx, parsed)
	if err != nil {
		fail(err.Error())
		return
	}
	people := make([]Participant, 0, len(waiting))
	for _, person := range waiting {
		people = append(people, Participant{JID: person.JID.String()})
	}
	s.out.send(Frame{T: "group_requests", JID: jid, Participants: people})
}

// groupRequest lets one person waiting into a group, or turns them away, and
// answers with the people still waiting so the card redraws from the server's
// list rather than from the change that was asked for.
func (s *session) groupRequest(ctx context.Context, jid string, participant string, approve bool) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_request", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_request", Why: "this store is not paired"})
		return
	}
	group, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if group.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_request", Why: "that jid is not a group"})
		return
	}
	who, err := types.ParseJID(normaliseJID(participant))
	if err != nil {
		fail("that is not a number or a jid: " + participant)
		return
	}
	action := whatsmeow.ParticipantChangeReject
	if approve {
		action = whatsmeow.ParticipantChangeApprove
	}
	if _, err := s.client.UpdateGroupRequestParticipants(ctx, group, []types.JID{who}, action); err != nil {
		fail(err.Error())
		return
	}
	waiting, err := s.client.GetGroupRequestParticipants(ctx, group)
	if err != nil {
		fail(err.Error())
		return
	}
	people := make([]Participant, 0, len(waiting))
	for _, person := range waiting {
		people = append(people, Participant{JID: person.JID.String()})
	}
	s.out.send(Frame{T: "group_requests", JID: jid, Participants: people})
}

// revokeMessage takes a message back from everyone. WhatsApp calls it a revoke:
// the message is replaced by a tombstone for every recipient, which is what
// "delete for everyone" does.
func (s *session) revokeMessage(ctx context.Context, jid, id string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "revoke_message", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "revoke_message", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if strings.TrimSpace(id) == "" {
		fail("a revoke needs the message it takes back")
		return
	}
	revoke := s.client.BuildRevoke(chat, types.EmptyJID, types.MessageID(id))
	resp, err := s.client.SendMessage(ctx, chat, revoke)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "revoked", JID: jid, ID: id, TS: resp.Timestamp.UnixMilli()})
}

// editMessage changes the text of a message this account sent. WhatsApp keeps
// the original and marks the new one as an edit, which is what BuildEdit does.
func (s *session) editMessage(ctx context.Context, jid, id, text string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "edit_message", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "edit_message", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if strings.TrimSpace(text) == "" {
		fail("an edit needs some text")
		return
	}
	if strings.TrimSpace(id) == "" {
		fail("an edit needs the message it changes")
		return
	}
	edit := s.client.BuildEdit(chat, types.MessageID(id), &waE2E.Message{Conversation: proto.String(text)})
	resp, err := s.client.SendMessage(ctx, chat, edit)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "edited", JID: jid, ID: id, TS: resp.Timestamp.UnixMilli()})
}

// presenceSubscribe asks WhatsApp to report when one person comes online and
// when they type in a chat. Nothing arrives until it is asked for.
func (s *session) presenceSubscribe(ctx context.Context, jid string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "presence_subscribe", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "presence_subscribe", Why: "this store is not paired"})
		return
	}
	who, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if err := s.client.SubscribePresence(ctx, who); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "presence_subscribed", JID: jid})
}

// markRead tells WhatsApp that messages have been read. A read receipt names
// the messages it covers, and in a group it also names who sent them, because
// WhatsApp keeps one receipt per sender.
func (s *session) markRead(ctx context.Context, jid string, ids []string, sender string, ts int64) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "mark_read", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "mark_read", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	from := chat
	if strings.TrimSpace(sender) != "" {
		if parsed, err := types.ParseJID(normaliseJID(sender)); err == nil {
			from = parsed
		}
	}
	named := make([]types.MessageID, 0, len(ids))
	for _, id := range ids {
		if strings.TrimSpace(id) != "" {
			named = append(named, types.MessageID(id))
		}
	}
	if len(named) == 0 {
		fail("a read receipt needs the messages it covers")
		return
	}
	when := time.UnixMilli(ts)
	if ts <= 0 {
		when = time.Now()
	}
	if err := s.client.MarkRead(ctx, named, when, chat, from); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "read_marked", JID: jid, Ids: ids})
}

// markPlayed tells WhatsApp that a voice note has been played. WhatsApp keeps
// a played receipt per message, so this names the one message, and in a group
// it names who sent it, the same way a read receipt does.
func (s *session) markPlayed(ctx context.Context, jid, id, sender string, ts int64) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "mark_played", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "mark_played", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if strings.TrimSpace(id) == "" {
		fail("a played receipt needs the message it covers")
		return
	}
	from := chat
	if strings.TrimSpace(sender) != "" {
		if parsed, err := types.ParseJID(normaliseJID(sender)); err == nil {
			from = parsed
		}
	}
	when := time.UnixMilli(ts)
	if ts <= 0 {
		when = time.Now()
	}
	receipt := []types.MessageID{types.MessageID(id)}
	if err := s.client.MarkRead(ctx, receipt, when, chat, from, types.ReceiptTypePlayed); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "played_marked", JID: jid, Ids: []string{id}})
}

// typing tells the chat that this account is typing, or has stopped. WhatsApp
// shows it to the other person and forgets it if nothing follows.
func (s *session) typing(ctx context.Context, jid, state string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "typing", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "typing", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	presence := types.ChatPresenceComposing
	if state != "start" {
		presence = types.ChatPresencePaused
	}
	if err := s.client.SendChatPresence(ctx, chat, presence, types.ChatPresenceMediaText); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "typing_set", JID: jid, Kind: state})
}

// pollVote votes on a poll, or withdraws this account's vote when the list is
// empty. WhatsApp identifies the poll by the message it was sent as, so the
// vote carries that message's sender and time as well as its id.
func (s *session) pollVote(ctx context.Context, jid, id, sender string, ts int64, fromMe bool, options []string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "poll_vote", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "poll_vote", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	from, err := types.ParseJID(normaliseJID(sender))
	if err != nil {
		fail("the poll's sender is not a jid: " + sender)
		return
	}
	if strings.TrimSpace(id) == "" {
		fail("a vote needs the poll it is on")
		return
	}
	info := &types.MessageInfo{
		ID:        types.MessageID(id),
		Chat:      chat,
		Sender:    from,
		Timestamp: time.UnixMilli(ts),
		IsFromMe:  fromMe,
	}
	vote, err := s.client.BuildPollVote(ctx, info, options)
	if err != nil {
		fail(err.Error())
		return
	}
	resp, err := s.client.SendMessage(ctx, chat, vote)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "poll_voted", JID: jid, ID: id, Ids: options, TS: resp.Timestamp.UnixMilli()})
}

// reactMessage puts one emoji on a message, or takes this account's own off
// when the emoji is empty. WhatsApp keeps one reaction per person per message,
// so sending a new one replaces the old.
func (s *session) reactMessage(ctx context.Context, jid, id, emoji string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "react_message", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "react_message", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if strings.TrimSpace(id) == "" {
		fail("a reaction needs the message it goes on")
		return
	}
	me := s.client.Store.ID.ToNonAD()
	react := s.client.BuildReaction(chat, me, types.MessageID(id), emoji)
	resp, err := s.client.SendMessage(ctx, chat, react)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "reacted", JID: jid, ID: id, Emoji: emoji, TS: resp.Timestamp.UnixMilli()})
}

// labelEdit creates a label, renames one, or deletes one. A label lives on the
// account as an app-state patch, like a pin or a mute, so a second device sees
// the same labels. An empty id is how a new label goes out: WhatsApp assigns it,
// and the answer names the id this client sent rather than inventing one.
func (s *session) labelEdit(ctx context.Context, id, name string, color int32, deleted bool) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "label_edit", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "label_edit", Why: "this store is not paired"})
		return
	}
	if deleted && id == "" {
		fail("there is no label to delete without an id")
		return
	}
	if !deleted && name == "" {
		fail("a label needs a name")
		return
	}
	patch := appstate.BuildLabelEdit(id, name, color, deleted)
	if err := s.client.SendAppState(ctx, patch); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "label_edit", ID: id, Name: name})
}

// setChatFlag pins a chat, archives it, or mutes it. These are app-state
// patches rather than messages: WhatsApp keeps them on the account, so a second
// device sees the same pin, and whatsmeow builds the patch.
func (s *session) setChatFlag(ctx context.Context, jid, what string, on bool, until int64) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "chat_flag", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "chat_flag", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	var patch appstate.PatchInfo
	switch what {
	case "pin":
		patch = appstate.BuildPin(parsed, on)
	case "archive":
		// The server wants the last message's time with an archive, and this
		// client does not keep one per chat here, so it sends now: the chat is
		// archived either way, and a chat with newer messages unarchives itself.
		patch = appstate.BuildArchive(parsed, on, time.Now(), nil)
	case "mute":
		var end *int64
		if on && until > 0 {
			end = &until
		}
		patch = appstate.BuildMuteAbs(parsed, on, end)
	case "unread":
		// A chat is kept unread through the same app-state patch that marks it
		// read, with the flag the other way round. The server wants the last
		// message's time with it, and this client does not keep one per chat
		// here, so it sends now - the same choice the archive patch above makes.
		patch = appstate.BuildMarkChatAsRead(parsed, false, time.Now(), nil)
	default:
		fail("that is not a chat flag this client sets: " + what)
		return
	}
	if err := s.client.SendAppState(ctx, patch); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "chat_flag", JID: jid, What: what, On: on})
}

// disappearing sets the disappearing-message timer for one chat. WhatsApp allows
// a small set of durations and refuses the rest, so the duration goes in seconds
// and the library is the one that says no.
func (s *session) disappearing(ctx context.Context, jid string, secs int64) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "disappearing", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "disappearing", Why: "this store is not paired"})
		return
	}
	chat, err := types.ParseJID(normaliseJID(jid))
	if err != nil {
		fail("that is not a number or a jid: " + jid)
		return
	}
	if secs < 0 {
		fail("a disappearing timer cannot be negative")
		return
	}
	if err := s.client.SetDisappearingTimer(ctx, chat, time.Duration(secs)*time.Second, time.Now()); err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "disappearing_set", JID: jid, Seconds: secs})
}

// profileSet changes what this account says about itself. A linked device can
// set the about text and nothing else: whatsmeow has no way to set the push name
// or the account photo, so those say so instead of failing obscurely.
func (s *session) profileSet(ctx context.Context, field, value string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "profile_set", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "profile_set", Why: "this store is not paired"})
		return
	}
	switch field {
	case "about":
		text := strings.TrimSpace(value)
		if err := s.client.SetStatusMessage(ctx, types.SetStatusInput{Text: &text}); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "profile_set", About: text})
	case "pushname":
		// The name people see is an app-state setting, the same way a pin is:
		// WhatsApp Web changes it from a linked device with this patch, and the
		// client keeps the name it just set so the card draws the new one.
		name := strings.TrimSpace(value)
		if name == "" {
			fail("a name cannot be empty")
			return
		}
		if err := s.client.SendAppState(ctx, appstate.BuildSettingPushName(name)); err != nil {
			fail(err.Error())
			return
		}
		// The client's own copy is what the card reads back, so it is set here
		// too: the patch tells WhatsApp, and this keeps the answer consistent
		// without asking the server to repeat it.
		s.client.Store.PushName = name
		s.out.send(Frame{T: "profile_set", PushName: name})
	case "photo":
		s.out.send(Frame{T: "unsupported", What: "profile_set", Why: "a linked device cannot change the account photo"})
	default:
		fail("a profile has nothing called " + field)
	}
}

// profileGet reports what this account says about itself: the number, the name
// it goes by, its about text and how many devices are linked. whatsmeow answers
// this for the account's own jid, and the push name comes from the client's own
// store because UserInfo does not carry it.
func (s *session) profileGet(ctx context.Context) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "profile_get", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "profile_get", Why: "this store is not paired"})
		return
	}
	me := s.client.Store.ID.ToNonAD()
	info, err := s.client.GetUserInfo(ctx, []types.JID{me})
	if err != nil {
		fail(err.Error())
		return
	}
	user := info[me]
	s.out.send(Frame{
		T:        "profile",
		JID:      me.String(),
		PushName: s.client.Store.PushName,
		About:    user.Status,
		Devices:  len(user.Devices),
	})
}

// groupInvite asks for a group's invite link, or for a new one when reset is
// set. Revoking is the same call: WhatsApp replaces the link rather than
// deleting it, so the old one stops working and the answer is the new one.
func (s *session) groupInvite(ctx context.Context, jid string, reset bool) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_invite", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_invite", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if parsed.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_invite", Why: "that jid is not a group"})
		return
	}
	link, err := s.client.GetGroupInviteLink(ctx, parsed, reset)
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "group_invite", JID: jid, Link: link})
}

// groupSet changes one thing about a group: the name, the topic, the photo (a
// path, read here) and the four rules. Anything else is refused with a sentence
// that names it rather than being guessed at.
func (s *session) groupSet(ctx context.Context, jid, field, value string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "group_set", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_set", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		fail("that is not a jid: " + err.Error())
		return
	}
	if parsed.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_set", Why: "that jid is not a group"})
		return
	}
	switch field {
	case "name":
		name := strings.TrimSpace(value)
		if name == "" {
			fail("a group needs a name")
			return
		}
		if utf8.RuneCountInString(name) > 25 {
			fail("a group name is at most 25 characters")
			return
		}
		if err := s.client.SetGroupName(ctx, parsed, name); err != nil {
			fail(err.Error())
			return
		}
		// The answer carries the name the server accepted, so the screen shows
		// that rather than the words that were typed.
		s.out.send(Frame{T: "group_set", JID: jid, Subject: name})
	case "locked":
		if err := s.client.SetGroupLocked(ctx, parsed, value == "true"); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	case "announce":
		if err := s.client.SetGroupAnnounce(ctx, parsed, value == "true"); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	case "photo":
		// A photo is a file, so the value is a path: the sidecar reads it, and a
		// path that is not a file is refused with the sentence the read gave.
		data, err := os.ReadFile(strings.TrimSpace(value))
		if err != nil {
			fail("could not read that file: " + err.Error())
			return
		}
		if _, err := s.client.SetGroupPhoto(ctx, parsed, data); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	case "topic":
		// whatsmeow reads the id of the topic being replaced itself when it is
		// not given one, and an empty topic deletes the description, which is
		// what a person who cleared the box asked for.
		if err := s.client.SetGroupTopic(ctx, parsed, "", "", value); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	case "join_approval":
		if err := s.client.SetGroupJoinApprovalMode(ctx, parsed, value == "true"); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	case "member_add_mode":
		mode := types.GroupMemberAddMode(value)
		if mode != types.GroupMemberAddModeAdmin && mode != types.GroupMemberAddModeAllMember {
			fail("that is not a way to add people: " + value)
			return
		}
		if err := s.client.SetGroupMemberAddMode(ctx, parsed, mode); err != nil {
			fail(err.Error())
			return
		}
		s.out.send(Frame{T: "group_set", JID: jid})
	default:
		fail("this route changes a group's name, its lock, who may post, whether joining needs approval and who may add people, and nothing else about it yet: " + field)
	}
}

// channelFollow follows or unfollows a channel. The answer repeats what was
// asked for, so a screen shows the state the server accepted rather than the one
// the key assumed.
func (s *session) channelFollow(ctx context.Context, jid string, on bool) {
	parsed, ok := s.channelJID(jid, "channel_follow")
	if !ok {
		return
	}
	var err error
	if on {
		err = s.client.FollowNewsletter(ctx, parsed)
	} else {
		err = s.client.UnfollowNewsletter(ctx, parsed)
	}
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_follow", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "channel_follow", ID: jid, On: on})
}

// channelMute mutes or unmutes a channel's notifications.
func (s *session) channelMute(ctx context.Context, jid string, on bool) {
	parsed, ok := s.channelJID(jid, "channel_mute")
	if !ok {
		return
	}
	if err := s.client.NewsletterToggleMute(ctx, parsed, on); err != nil {
		s.out.send(Frame{T: "error", What: "channel_mute", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "channel_mute", ID: jid, On: on})
}

// channelJID parses a channel jid and refuses anything else with a sentence,
// because every channel route needs one and a wrong answer here would be a
// wrong answer on all of them.
func (s *session) channelJID(jid string, what string) (types.JID, bool) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: what, Why: "this store is not paired"})
		return types.JID{}, false
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		s.out.send(Frame{T: "error", What: what, Why: "that is not a jid: " + err.Error()})
		return types.JID{}, false
	}
	if parsed.Server != types.NewsletterServer {
		s.out.send(Frame{T: "unsupported", What: what, Why: "that jid is not a channel"})
		return types.JID{}, false
	}
	return parsed, true
}

// channelCreate makes a channel and answers what it is, so the screen can open
// it rather than guess its id. WhatsApp wants the account to have accepted its
// channel terms first; if it has not, the server's refusal is passed on as it
// came, because the fix is a decision on the phone, not something to paper over.
func (s *session) channelCreate(ctx context.Context, name, description string) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "channel_create", Why: "this store is not paired"})
		return
	}
	if strings.TrimSpace(name) == "" {
		s.out.send(Frame{T: "error", What: "channel_create", Why: "a channel needs a name"})
		return
	}
	meta, err := s.client.CreateNewsletter(ctx, whatsmeow.CreateNewsletterParams{
		Name:        name,
		Description: description,
	})
	if err != nil {
		s.out.send(Frame{T: "error", What: "channel_create", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "channel", Channel: channelOf(meta.ID.String(), meta)})
}

// channels answers the channels this account follows. Following none is an
// empty list, which is true; a store with no pairing is refused, because an
// empty list there would look like an account that follows nothing.
func (s *session) channels(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "channels", Why: "this store is not paired"})
		return
	}
	list, err := s.client.GetSubscribedNewsletters(ctx)
	if err != nil {
		s.out.send(Frame{T: "error", What: "channels", Why: err.Error()})
		return
	}
	out := make([]ChannelInfo, 0, len(list))
	for _, meta := range list {
		out = append(out, *channelOf(meta.ID.String(), meta))
	}
	s.out.send(Frame{T: "channels", Channels: out})
}

// statusPrivacy answers who this account's statuses go to. whatsmeow returns the
// rules as a list; the first is the one in force, and its type plus how many
// people it names is what a person needs to see. An account that has never
// changed it reports the default, which is said rather than shown as a choice.
func (s *session) statusPrivacy(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "status_privacy", Why: "this store is not paired"})
		return
	}
	rules, err := s.client.GetStatusPrivacy(ctx)
	if err != nil {
		s.out.send(Frame{T: "error", What: "status_privacy", Why: err.Error()})
		return
	}
	frame := Frame{T: "status_privacy", StatusDefault: true}
	if len(rules) > 0 {
		frame.StatusRule = string(rules[0].Type)
		frame.StatusListed = len(rules[0].List)
		frame.StatusDefault = rules[0].IsDefault
	}
	s.out.send(frame)
}

// privacyInfo reads the account's privacy settings. whatsmeow caches them and
// fetches when the cache is empty, which is what a settings screen wants: it is
// not a live view, and hammering the server for it would be rude.
func (s *session) privacyInfo(ctx context.Context) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "privacy_get", Why: "this store is not paired"})
		return
	}
	settings, err := s.client.TryFetchPrivacySettings(ctx, false)
	if err != nil {
		s.out.send(Frame{T: "error", What: "privacy_get", Why: err.Error()})
		return
	}
	s.out.send(Frame{T: "privacy", Privacy: &Privacy{
		LastSeen:     string(settings.LastSeen),
		ProfilePhoto: string(settings.Profile),
		Status:       string(settings.Status),
		ReadReceipts: string(settings.ReadReceipts),
		GroupAdd:     string(settings.GroupAdd),
	}})
}

// privacySet changes one privacy setting and answers every setting the server
// returned, so a screen shows the account's state rather than the value the key
// asked for. whatsmeow's own words travel: a mapping done here would be a second
// place to get "contact_blacklist" wrong.
func (s *session) privacySet(ctx context.Context, field, value string) {
	fail := func(why string) {
		s.out.send(Frame{T: "error", What: "privacy_set", Why: why})
	}
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "privacy_set", Why: "this store is not paired"})
		return
	}
	var name types.PrivacySettingType
	switch field {
	case "last_seen":
		name = types.PrivacySettingTypeLastSeen
	case "profile_photo":
		name = types.PrivacySettingTypeProfile
	case "status":
		name = types.PrivacySettingTypeStatus
	case "read_receipts":
		name = types.PrivacySettingTypeReadReceipts
	case "group_add":
		name = types.PrivacySettingTypeGroupAdd
	default:
		fail("that is not a privacy setting this client changes: " + field)
		return
	}
	// The value has to be one of the words the setting accepts. Sending
	// something else would either be ignored or set something unexpected.
	allowed := map[string]bool{
		"all": true, "contacts": true, "contact_blacklist": true, "contact_allowlist": true,
		"none": true, "match_last_seen": true, "known": true, "on_standard": true, "off": true,
	}
	if !allowed[value] {
		fail("that is not a value WhatsApp uses: " + value)
		return
	}
	settings, err := s.client.SetPrivacySetting(ctx, name, types.PrivacySetting(value))
	if err != nil {
		fail(err.Error())
		return
	}
	s.out.send(Frame{T: "privacy", Privacy: &Privacy{
		LastSeen:     string(settings.LastSeen),
		ProfilePhoto: string(settings.Profile),
		Status:       string(settings.Status),
		ReadReceipts: string(settings.ReadReceipts),
		GroupAdd:     string(settings.GroupAdd),
	}})
}

// groupInfo asks the server what a group says about itself. whatsmeow keeps no
// copy of this, so it is a request every time, and a failure is reported as one
// rather than as an empty group.
func (s *session) groupInfo(ctx context.Context, jid string) {
	if !s.paired() {
		s.out.send(Frame{T: "unsupported", What: "group_info", Why: "this store is not paired"})
		return
	}
	parsed, err := types.ParseJID(jid)
	if err != nil {
		s.out.send(Frame{T: "error", What: "group_info", Why: "that is not a jid: " + err.Error()})
		return
	}
	if parsed.Server != types.GroupServer {
		s.out.send(Frame{T: "unsupported", What: "group_info", Why: "that jid is not a group"})
		return
	}
	group, err := s.client.GetGroupInfo(ctx, parsed)
	if err != nil {
		s.out.send(Frame{T: "error", What: "group_info", Why: err.Error()})
		return
	}
	people := make([]Participant, 0, len(group.Participants))
	for _, p := range group.Participants {
		people = append(people, Participant{
			JID:   p.JID.String(),
			Admin: p.IsAdmin || p.IsSuperAdmin,
		})
	}
	s.out.send(Frame{
		T:            "group",
		JID:          jid,
		Subject:      group.Name,
		Participants: people,
		Locked:       group.IsLocked,
		Announce:     group.IsAnnounce,
		JoinApproval: group.IsJoinApprovalRequired,
		MemberAddMode: string(group.MemberAddMode),
		Topic:         group.Topic,
		// whatsmeow reports a group's timer; a one-to-one chat has none to
		// report, which is why only this frame carries it.
		Disappearing: int64(group.DisappearingTimer),
	})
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
	// Some events are not messages of their own. A reaction, a revoke and an
	// edit each name a message that already exists, and reporting them as
	// messages would leave an empty bubble behind every one of them.
	if react := v.Message.GetReactionMessage(); react != nil {
		s.out.send(Frame{
			T:     "reaction",
			Chat:  v.Info.Chat.String(),
			ID:    react.GetKey().GetID(),
			From:  v.Info.Sender.String(),
			Emoji: react.GetText(),
			TS:    v.Info.Timestamp.UnixMilli(),
		})
		return
	}
	if proto := v.Message.GetProtocolMessage(); proto != nil {
		target := proto.GetKey().GetID()
		switch proto.GetType() {
		case waE2E.ProtocolMessage_REVOKE:
			s.out.send(Frame{T: "message_revoked", Chat: v.Info.Chat.String(), ID: target})
			return
		case waE2E.ProtocolMessage_MESSAGE_EDIT:
			edited := proto.GetEditedMessage()
			text := edited.GetConversation()
			if text == "" && edited.GetExtendedTextMessage() != nil {
				text = edited.GetExtendedTextMessage().GetText()
			}
			s.out.send(Frame{
				T:    "message_edited",
				Chat: v.Info.Chat.String(),
				ID:   target,
				Text: text,
				TS:   v.Info.Timestamp.UnixMilli(),
			})
			return
		}
	}
	text := v.Message.GetConversation()
	if text == "" {
		if ext := v.Message.GetExtendedTextMessage(); ext != nil {
			text = ext.GetText()
		}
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
	if kind, mime, caption, size, ok := describeMedia(v.Message); ok {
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
			LastTS: int64(c.GetLastMsgTimestamp()),
		}
		s.mu.Unlock()

		s.out.send(Frame{
			T:      "conversation",
			Chat:   jid,
			Name:   c.GetName(),
			Unread: int(c.GetUnreadCount()),
			TS:     int64(c.GetLastMsgTimestamp()),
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
			s.out.send(Frame{
				T:      "history_message",
				Chat:   jid,
				ID:     key.GetID(),
				From:   from,
				FromMe: key.GetFromMe(),
				Text:   text,
				TS:     int64(info.GetMessageTimestamp()),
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
	case *events.Connected:
		s.out.send(Frame{T: "state", Connected: true, LoggedIn: s.paired(), Me: s.me()})
	case *events.Disconnected:
		s.out.send(Frame{T: "state", Connected: false, LoggedIn: s.paired(), Me: s.me()})
	case *events.LoggedOut:
	case *events.LabelEdit:
		// A label was edited, here or on another device. WhatsApp sends the whole
		// label with the edit, and there is no call that lists labels, so the list
		// this client shows is kept from these events - the full sync at connect
		// sends one per label.
		name := ""
		color := int32(0)
		deleted := false
		if v.Action != nil {
			name = v.Action.GetName()
			color = v.Action.GetColor()
			deleted = v.Action.GetDeleted()
		}
		s.out.send(Frame{T: "label", ID: v.LabelID, Name: name, Color: color, Deleted: deleted})
		s.out.send(Frame{T: "state", Connected: false, LoggedIn: false})
	case *events.DeleteChat:
		// A chat deleted on another device. WhatsApp deletes the conversation
		// everywhere, so the row and its messages go here too rather than being
		// left behind as an empty chat.
		jid := v.JID.String()
		s.mu.Lock()
		delete(s.chats, jid)
		s.mu.Unlock()
		s.out.send(Frame{T: "chat_delete", Chat: jid})
	case *events.ClearChat:
		// A chat cleared on another device. WhatsApp's clear takes everything
		// older than the moment it happened and keeps what came after, so the
		// moment travels rather than a bare "clear it".
		if v.Action == nil {
			return
		}
		jid := v.JID.String()
		before := v.Timestamp.UnixMilli()
		s.out.send(Frame{T: "chat_clear", Chat: jid, TS: before})
	case *events.MarkChatAsRead:
		// A whole chat read or unread on another device. Without this a chat
		// read on the phone keeps its badge here until a sync arrives.
		if v.Action == nil {
			return
		}
		jid := v.JID.String()
		read := v.Action.GetRead()
		s.out.send(Frame{T: "chat_read", Chat: jid, Read: &read})
	case *events.Archive:
		// A chat archived or unarchived on another device. The chat list has no
		// other way to hear about it, so without this a chat archived on the
		// phone sits in this client's inbox.
		if v.Action == nil {
			return
		}
		jid := v.JID.String()
		archived := v.Action.GetArchived()
		s.mu.Lock()
		chat := s.chats[jid]
		chat.JID = jid
		chat.Archived = archived
		s.chats[jid] = chat
		s.mu.Unlock()
		s.out.send(Frame{T: "chat_archive", Chat: jid, Archived: &archived})
	case *events.GroupInfo:
		// A group's subject can change on somebody else's phone, and this event is
		// the only way the chat list hears about it: without it the row keeps the
		// old name until a history sync happens to come along. It goes out as the
		// same conversation frame a sync uses, so the backend has one shape for
		// "this chat is called this".
		if v.Name != nil && v.Name.Name != "" {
			jid := v.JID.String()
			s.mu.Lock()
			chat := s.chats[jid]
			chat.JID = jid
			chat.Name = v.Name.Name
			s.chats[jid] = chat
			s.mu.Unlock()
			s.out.send(Frame{
				T:      "conversation",
				Chat:   jid,
				Name:   v.Name.Name,
				Unread: chat.Unread,
				TS:     chat.LastTS,
			})
		}
	case *events.Message:
		s.emitMessage(v)
	case *events.Receipt:
		s.emitReceipt(v)
	case *events.Presence:
		state := "available"
		if v.Unavailable {
			state = "unavailable"
		}
		s.out.send(Frame{
			T:    "presence",
			From: v.From.String(),
			Kind: state,
			TS:   v.LastSeen.UnixMilli(),
		})
	case *events.ChatPresence:
		// WhatsApp says "composing" while someone types and "paused" when they
		// stop; a voice note being recorded is composing with audio media.
		state := "paused"
		if v.State == types.ChatPresenceComposing {
			state = "composing"
			if v.Media == types.ChatPresenceMediaAudio {
				state = "recording"
			}
		}
		s.out.send(Frame{
			T:    "chat_presence",
			Chat: v.Chat.String(),
			From: v.Sender.String(),
			Kind: state,
		})
	case *events.HistorySync:
		s.streamHistory(v)
	}
}

