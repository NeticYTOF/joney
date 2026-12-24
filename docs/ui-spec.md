# Joney - terminal WhatsApp client: UI specification

Version 1.0, 24 December 2026. Written for the person (or model) building the interface. It is a build document, not a proposal: where it says a key does something, that is the binding; where it says a region is 32 columns, that is the default.

Read sections 1 to 9 before writing any code. Sections 10 onward are the screens. Section 11 is the build order.

---

## 1. What Joney is, and the two halves

Joney is a WhatsApp client that runs in a terminal. Rust, ratatui for the UI, a separate local daemon for the WhatsApp work.

There are three pieces:

1. **The bridge.** `go-whatsapp-web-multidevice` (GOWA, whatsmeow under it). It holds the WhatsApp session, talks to WhatsApp's servers, and exposes a REST API plus a WebSocket. It is the only thing that touches WhatsApp.
2. **The daemon.** Joney's own Rust backend. It wraps the bridge: authenticates to it, keeps a local store (messages, chats, local-only state), multiplexes the WebSocket, retries, downloads and decodes media, and serves a small local interface to the UI. The UI never speaks to GOWA directly.
3. **The UI.** This document. It renders state, takes keys, and sends commands to the daemon. It owns no network code, no decoding beyond what is described in section 9, and no persistence beyond drafts and view state.

Two people can build these in parallel because section 2 fixes the interface between daemon and UI. If the UI needs a field, it is in section 2. If it is not in section 2, the UI does not get it.

### The hard constraints, stated once

- **Low memory.** Idle under 45 MB resident for the UI process. A chat with 5,000 messages loaded under 120 MB. These are budgets, not aspirations: section 9 defines what breaks them.
- **Fast.** A keypress produces a frame in under 16 ms. Opening a chat from local store in under 150 ms, from the network in under 400 ms.
- **Lazy.** Only what is on screen is rendered, decoded, or fetched. Nothing is preloaded "just in case". History loads when the user scrolls to it.
- **Everything WhatsApp Web has**, except where the bridge physically cannot do it (section 3 lists those, screen by screen).

---

## 2. The daemon interface

The UI talks to the daemon over a local socket (Unix domain socket; named pipe on Windows). Two channels: a request/response command channel, and a push event stream. Both carry JSON or a compact binary encoding of the same shapes. Field names below are the contract.

### 2.1 Entities

```
Account
  device_id      string     GOWA device slot id
  jid            string     "9198...@s.whatsapp.net", empty until paired
  phone          string     digits, no plus
  display_name   string
  state          enum       disconnected | connecting | connected | logged_in
  is_business    bool

Chat
  jid              string    "…@s.whatsapp.net" | "…@g.us" | "…@newsletter" | "status@broadcast"
  kind             enum      dm | group | channel | status | broadcast
  name             string    resolved display name
  last_message_at  timestamp
  preview          string?   last message, one line, already truncated to 120 chars by the daemon
  preview_kind     enum?     text | image | video | audio | voice | document | sticker | gif | location | contact | poll | system | call
  archived         bool
  ephemeral_secs   int       0 = off
  labels           string[]  label ids
  unread           bool      from WhatsApp's own unread list
  unread_count     int?      null when unknown (see 3.2)
  pinned           bool      local-only, daemon-owned
  muted_until      timestamp? local-only, daemon-owned; null = not muted
  draft            string?   local-only
  last_read_at     timestamp? local-only watermark

Message
  id            string
  chat_jid      string
  sender_jid    string
  sender_name   string
  ts            timestamp
  from_me       bool
  kind          enum      text | image | video | gif | audio | voice | document | sticker |
                          location | live_location | contact | contacts | poll | system | call | revoked
  text          string?   body or caption; for system, the rendered line
  reply_to      string?   message id
  reply_preview string?   quoted body, one line, daemon-truncated
  media         Media?
  reactions     Reaction[]
  edited_at     timestamp?   set when the daemon has seen an edit for this message
  starred       bool         local-only
  forwarded     int          forwarding score, 0 when not forwarded
  view_once     bool
  expires_at    timestamp?   disappearing message expiry
  ack           enum         pending | sent | delivered | read | played   (own messages only)
  poll          Poll?
  location      Location?
  contacts      ContactCard[]?

Media
  kind          enum      image | video | gif | audio | voice | document | sticker
  mime          string
  filename      string?
  bytes         int
  width         int?      pixels, when known
  height        int?
  seconds       int?
  state         enum      remote | downloading | ready | failed | expired
  local_path    string?   only when state = ready
  thumb         bytes?    ≤ 32x32 RGB, only if already fetched; never a reason to fetch

Reaction
  emoji         string
  sender_jid    string
  sender_name   string
  ts            timestamp

Poll
  question      string
  options       PollOption[]
  max_answers   int
  my_votes      string[]   option names the account picked
PollOption
  name          string
  votes         int
  voters        string[]?  only loaded on demand for a poll the user opens

Event (push, newest first is not guaranteed; use ts)
  MessageNew{message}            MessageEdit{id, chat_jid, text, edited_at}
  MessageRevoked{id, chat_jid}   MessageDeleted{id, chat_jid}
  ReactionChanged{message_id, chat_jid, reactions[]}
  Receipt{message_ids[], chat_jid, kind: delivered|read|played, from_jid}
  ChatUpsert{chat}               ChatRemoved{jid}
  ChatFlagChanged{jid, archived?, pinned?, muted_until?, unread?}
  Presence{jid, state: available|unavailable, last_seen?}
  ChatPresence{jid, state: typing|recording|paused}
  GroupParticipantsChanged{group_jid, added[], removed[], promoted[], demoted[]}
  GroupInfoChanged{group_jid, fields[]}
  LabelChanged{labels[]}
  NewsletterUpdate{jid, reactions?, views?, forwards?}
  CallOffer{call_id, from_jid, group_jid?}  CallState{call_id, state}
  AccountState{account}
  SendQueued{client_id, chat_jid}  SendResult{client_id, ok, message_id?, error?}
  MediaProgress{message_id, chat_jid, percent}  MediaReady{message_id, chat_jid, media}
  Backlog{chat_jid, count}        (older messages arrived from a history request)
```

### 2.2 Commands

Every command is a request with an id and returns either an ok or an error with a code and a human string. Commands that change something the user can see are **optimistic**: the UI applies the change immediately, the daemon confirms or reverses it, and `client_id` ties the two together.

```
send_text{chat_jid, text, reply_to?, mentions[], client_id}
send_media{chat_jid, path, kind, caption?, reply_to?, voice_note?, view_once?, client_id}
react{chat_jid, message_id, emoji}
unreact{chat_jid, message_id}
edit{chat_jid, message_id, text}
revoke{chat_jid, message_id}
delete_local{chat_jid, message_id}
forward{chat_jid, message_id, to_jid[]}
star{chat_jid, message_id, on}
mark_read{chat_jid, up_to_message_id?}
mark_unread{chat_jid}
mark_played{chat_jid, message_id}
typing{chat_jid, state: start|stop}
pin{chat_jid, on}        mute{chat_jid, until?}        archive{chat_jid, on}
disappearing{chat_jid, secs}
label_add{chat_jid, label_id}   label_remove{chat_jid, label_id}
poll_vote{chat_jid, message_id, options[]}
load_older{chat_jid, count}
load_messages{chat_jid, before?, limit}
download_media{chat_jid, message_id, want: thumb|full}
presence_subscribe{jid}
contact_list{}  contact_info{jid}  avatar{jid}
group_info{jid}  group_participants{jid}
group_add{jid, participants[]}  group_remove{jid, participants[]}
group_promote{jid, participants[]}  group_demote{jid, participants[]}
group_set{jid, field, value}     field: name|topic|photo|locked|announce|member_add_mode|join_approval
group_invite{jid}  group_revoke_invite{jid}  group_join{link}  group_leave{jid}
group_requests{jid}  group_request{jid, participant, approve}
newsletter_follow{id}  newsletter_unfollow{id}  newsletter_mute{id, on}
newsletter_directory{view?, query?, cursor?}
newsletter_messages{id, before?, count?}
call_start{jid}  call_answer{call_id}  call_reject{call_id}  call_hangup{call_id}
account_login_qr{device_id}  account_login_code{device_id, phone}
account_logout{device_id}  account_reconnect{device_id}  account_list{}
profile_set{field, value}   field: pushname|about|photo
```

### 2.3 Rules the daemon owes the UI

- **One event stream, deduplicated.** GOWA can deliver the same event twice. The daemon drops duplicates by `(event, message id, timestamp)`.
- **Never block the UI.** Every command returns within 50 ms with "accepted" or an error. Slow work (media download, history, directory search) reports through events.
- **Local store first.** `load_messages` serves from disk instantly and reports `Backlog` when it has fetched more. The UI never waits on the network to draw a chat it has seen before.
- **Own sends are not echoed by the bridge.** GOWA does not emit an event for messages it sends through its API. The daemon inserts them locally and reconciles on `SendResult`.
- **Text is pre-truncated for single-line uses** (`preview`, `reply_preview`). The UI does not measure and slice strings for the list.

---

## 3. What the bridge can and cannot do

GOWA version 10.9.0. This section exists so nobody builds a screen on data that does not exist. "Not exposed" means the UI must show the surface honestly, not fake it.

### 3.1 Real-time channel

Use the bridge's WebSocket, `/ws?device_id=<id>&events=*`. Each frame is `{"code":"WEBHOOK_EVENT","message":"<event>","result":{...}}` where `result` is the webhook body. Event names: `message`, `message.reaction`, `message.revoked`, `message.edited`, `message.ack`, `message.deleted`, `chat_presence`, `presence`, `group.participants`, `group.info`, `group.joined`, `label.edit`, `label.association`, `newsletter.joined`, `newsletter.left`, `newsletter.message`, `newsletter.mute`, `call.offer`, `call.accept`, `call.reject`, `call.terminate`, `device.paired`, `device.connected`, `device.disconnected`, `device.logged_out`, `device.temporary_ban`, `device.reachout_timelock`.

Two things this means for the UI:

- Events missed while the socket is down are **not replayed**. On reconnect the daemon refetches the chat list and the open chat. The UI must survive a gap: it shows `reconnecting` in the status bar and re-renders from the refetched state when it lands.
- A socket that falls behind is **disconnected by the server**. Treat that as a reconnect, not an error.

### 3.2 Gaps, and what Joney does instead

| WhatsApp Web shows | Bridge reality | Joney's behaviour |
|---|---|---|
| Last-message preview in the list | `GET /chats` returns `jid`, `name`, `last_message_time`, `archived`, `ephemeral_expiration`, `labels`. No preview, no unread count, no pinned, no muted | One `GET /chat/{jid}/messages?limit=1` per **visible** row, cached forever after. Until it lands the row shows the time and nothing else. Never fetch for off-screen rows. |
| Unread count badge | No count field anywhere | Unread **membership** comes from WhatsApp's built-in Unread list (`GET /labels`, `type: UNREAD`, then `GET /chats?label_id=`). The **count** is the daemon's own: incoming messages newer than the local read watermark. Badge shows the count when the daemon has one, a dot when it does not. |
| Pinned chats | Pin is settable (`POST /chat/{jid}/pin`) and its state is not returned in any list | Pinned state is local. The daemon persists it, re-applies it on start, and the UI marks the group header "pinned (local)". It can drift from the phone. |
| Muted chats | Same shape: settable, not listed | Local, same caveat. Muted chats still show unread; they do not raise a toast or a badge colour. |
| Ticks on your own messages | Not in the REST message payload | `message.ack` events only. Before any ack: `sent`. Then `delivered`, then `read`. A late `delivered` after a `read` never downgrades. |
| "Edited" marker | No field on the stored message | Daemon keeps an edit map from `message.edited` events. Edits made before Joney was first run are invisible. |
| Starred messages list | Star is settable, never listed | Local set. The starred view is "starred on this device". |
| Profile photos everywhere | `GET /user/avatar?phone=` per contact. Groups and channels have no read endpoint (group photo is settable only) | Contacts: avatar fetched lazily for visible rows only, cached on disk. Groups and channels: initials tile. Never a spinner for an avatar. |
| Status / stories viewing | Nothing. Posting works (`POST /send/message` to `status@broadcast` with colours; media with the reshare flag), deleting works | Posting and deleting are supported. **Viewing others' statuses is not exposed**; the Status screen says so in one line and offers posting only. |
| Privacy settings | `GET /user/my/privacy` is read-only | Read-only screen, fields shown with a "read-only through the bridge" note. |
| Linked devices | WhatsApp's own linked-device list is not exposed | The screen lists GOWA device slots (`GET /devices`), labelled "bridge accounts", not "linked devices". |
| Notification and appearance settings | Not exposed | Client-local settings. |
| Global message search | Only per-chat: `GET /chat/{jid}/messages?search=` | Fan-out: query the N most recent chats (default 40, cap 200), 6 at a time, cancellable, results stream in newest-first. The overlay says "searching 40 chats" so the user knows the scope. |
| Communities | `GET /group/info` carries `is_parent`, `linked_parent_jid`, `is_default_sub_group`. No community create or admin endpoints | Community view is read-only: the parent group, its sub-groups, its announcement group. |
| Calls | 1:1 voice only, beta: start, answer, hangup, status, media, recording, reject. Group calls no. Video experimental | Call UI is behind a setting, off by default, labelled beta. Incoming call is an overlay; group call offers reject only. |
| View-once media | The bridge hands over the file like any other | Honour-system gate: a full-cover "view once, Enter to open" tile; opening is once per session, then the tile is spent. |
| Sending a GIF | No GIF endpoint; `gif_playback` exists on receive only | GIF picker sends an mp4 through `/send/video`. It arrives as a looping video, not a GIF. Stated in the picker footer. |
| Typing indicators and presence | Receive works, but WhatsApp only sends presence while the device is marked available, and an available device **suppresses push notifications on the phone** | Presence is a setting, default **off**, with that consequence written next to it. When off: no presence dots, no typing lines. When on: dots and typing work. |

Anything not in this table is fully supported by the bridge and should be built without apology.

---
## 4. The terminal as a design surface

### 4.1 What the screen is made of

Everything is drawn on a character grid. There are no images in the ordinary sense, no gradients, no drop shadows, no rounded cards. The design comes from alignment, spacing, weight of colour, and one accent.

Rules:

- **One accent, everywhere.** A single orange. It marks the focused thing, the unread thing, and the active filter. Nothing else is orange. There is no second accent hue on any screen.
- **No gradients and no themes.** One palette, dark. A light palette may exist later as an accessibility setting; it is not a theme system.
- **No emoji in chrome.** Emoji are double-width and break alignment. Chrome uses single-width glyphs from the list in 4.3. Emoji appear only inside message bodies, reactions, and the emoji picker, where width is computed with a real East Asian width table.
- **Borders are optional.** Panes are separated by a one-column gutter filled with the ground colour, not by box-drawing frames. A frame is used only for overlays, where it communicates "this is modal".
- **Alignment is the design.** Names left, times right, badges right of the time. Every list row has the same column plan so the eye can run down it.

### 4.2 Palette

Truecolor with a 256-colour fallback. Values are for truecolor; the fallback column is the nearest safe index.

| Token | Hex | 256 | Used for |
|---|---|---|---|
| `ground` | `#0b0b0c` | 232 | App background, gutters |
| `panel` | `#121214` | 233 | List and thread background |
| `raised` | `#1a1a1d` | 234 | Overlay background, selected row |
| `line` | `#2a2a2e` | 236 | Overlay borders, dividers |
| `text` | `#e6e6e6` | 255 | Primary text |
| `dim` | `#8a8a90` | 245 | Timestamps, secondary text, metadata |
| `faint` | `#5a5a60` | 240 | Placeholders, disabled |
| `accent` | `#ff8a3d` | 209 | Focus, unread, active filter, self name |
| `accent_dim` | `#a3552a` | 130 | Accent on inactive panes |
| `danger` | `#ff5c5c` | 203 | Destructive, errors |
| `warn` | `#f2c14e` | 221 | Offline, reconnecting, pacing |
| `ok` | `#57c98a` | 114 | Connected, sent |
| `bubble_self` | `#16161a` | 235 | Background behind own messages |
| `badge` | `#ff8a3d` on `#0b0b0c` | - | Unread count |

Never colour text by sender. In a group, sender names are `accent` for you and `text` bold-ish (use the bold attribute) for others; the colour of the message body never changes.

### 4.3 Glyphs

Single-width only. The full allowed set for chrome:

```
● online        ○ offline        ◐ away/last seen
✓ sent          ✓✓ delivered    ✓✓ read (accent)
▶ playing       ⏸ paused        ■ stop
↓ download      ⇡ upload        ⟳ in progress
▁▂▃▄▅ voice waveform (5 levels)
│ quote bar      ┄ divider       ␣ space
• unread dot    ‹ › collapse    + add
⚑ pinned        ⌦ muted         ★ starred
@ mention       # channel       ▸ collapsed group
```

Box drawing for overlay frames: `┌ ┐ └ ┘ ─ │ ├ ┤`. One cell thick, `line` colour.

### 4.4 Spacing and rhythm

- One blank column of `ground` between panes. No inner padding on lists; a list row starts at column 1 of its pane.
- Overlays: one blank row inside the frame on all sides. Content never touches a border.
- Row heights are 1 for list rows, 1 per wrapped line in the thread.
- Headers are 1 row: name left, metadata right, `line` divider under it.

### 4.5 Time and dates

**12-hour clock, always.** `9:41 pm`, `12:05 am`. Never `21:41`.

- List row: `9:41 pm` for today, `Yesterday`, `Mon` within the last week, `22/12` within this year, `22/12/25` beyond.
- Thread date dividers: `Today`, `Yesterday`, `Monday 22 December`, `22 December 2025`.
- Message hover/tooltip and message info: full `Thu 24 Dec 2026, 11:44 am`.
- Relative times only where a duration is the point: "expires in 6 days", "muted for 8 hours".

### 4.6 Width and Unicode

- All layout arithmetic in display columns, not bytes or chars. Use a Unicode width table for message text, names, and emoji.
- Combining marks and ZWJ sequences are one cell where the table says so. If a name is wider than its column, truncate with `…` at a grapheme boundary.
- Right-to-left text renders in logical order with no bidi reshaping in v1; note it as a known limitation rather than half-doing it.

---

## 5. The frame: panes, focus, resizing

### 5.1 Regions

```
┌────┬──────────────────┬────────────────────────────────────┬──────────────────┐
│rail│ list             │ thread                             │ info             │
│ 5  │ 32 (24..48)      │ flex, min 34                       │ 34 (28..44)      │
└────┴──────────────────┴────────────────────────────────────┴──────────────────┘
 status bar: 1 row, spans everything
 banner (only when offline/reconnecting): 1 row above the status bar
```

- **Rail.** 5 columns. Vertical glyph column: chats, channels, calls, settings, plus account avatar tile at the bottom. Active item has `accent` glyph and a 1-column `accent` bar to its left.
- **List.** Chats, or whatever the rail section is. Default 32 columns, resizable 24 to 48.
- **Thread.** The conversation. Takes all remaining width, minimum 34.
- **Info.** Contact, group, channel, or settings detail. Hidden by default. 34 columns, 28 to 44.
- **Status bar.** Always the bottom row. Left: connection state and the single activity announcement. Middle: transient hints. Right: clock in 12-hour form and, when relevant, queue depth.
- **Banner.** Only for a state that outlives a toast: offline, reconnecting, logged out, account restricted. One row, `warn` or `danger`, spans full width above the status bar.

### 5.2 Sizes and what collapses first

The terminal size decides what exists, in this order:

| Width | What is shown |
|---|---|
| ≥ 132 | Rail, list, thread, info side by side. All four. |
| 110 to 131 | Info becomes an overlay drawer over the thread instead of a pane. Rail and list stay. |
| 96 to 109 | Rail collapses to 3 columns: glyph only, no left bar. List stays 32. |
| 80 to 95 | Rail hides entirely. List 28, thread the rest. Rail reachable with `Ctrl-1`..`Ctrl-4` (switches content in the list pane) and via `Ctrl-K`. |
| 64 to 79 | List and thread are a stack: one at a time. List on open, `Enter` pushes the thread, `Esc` pops back. Info and every overlay are full width. |
| < 64 or height < 16 | A single screen: `Joney needs at least 64x16. Now 58x14.` and nothing else. Resize is re-evaluated on every frame; no restart. |

Height: below 24 rows the banner takes priority over the rail's account tile, then the status bar's hint slot empties. The status bar is never removed.

### 5.3 Focus

Exactly one pane has focus. Focus is shown by the pane's active element using `accent`, and by an `accent` 1-column marker on the focused pane's left edge (rail excepted, it has its own bar).

- `Tab` cycles forward through the panes that currently exist, `Shift-Tab` backward. The order is list, thread, info, composer, back to list. The composer is a focus target; when it has focus, the cursor is a real terminal cursor.
- Focus follows intent: opening a chat puts focus in the thread; `i` opens info and focuses it; `Esc` from info returns focus to where it was.
- A pane that has never had focus shows nothing selected. There is no "selection" state that is also "unfocused".

### 5.4 Resizing panes

- `Ctrl-Left` / `Ctrl-Right` widen or narrow the focused pane by 2 columns (list and info only; the thread takes the remainder).
- Widths persist per section in the client's own state file. They are clamped to the table above on every resize, so a narrow terminal cannot leave a pane oversized when the terminal grows again.

---

## 6. How state is announced, once

This is a hard rule, because it is the thing naive implementations get wrong: **a widget never renders its own loading or error state.** There is one status line, one banner, and one toast stack, and everything else reports into them.

### 6.1 The vocabulary

| State | Where it appears | What it says | What the pane shows |
|---|---|---|---|
| **Loading** (first load, nothing yet) | Status bar left slot, and only there | `loading chats…`, `loading messages…`, `searching…` | Empty rows, no skeleton animation, no spinner inside the pane |
| **Empty** (loaded, genuinely nothing) | Inside the pane, centred | `no chats yet` plus one hint line naming the key that fixes it | Nothing else |
| **No results** | Inside the pane, centred | `no chats match "rahul"` plus `esc to clear` | The query is echoed so the user sees why it is empty |
| **Error** (a request failed) | Toast, plus the status bar's left slot in `danger` for 8 s | `couldn't load messages · Ctrl-R to retry` | The pane keeps whatever it had; it never blanks on error |
| **Offline** (bridge unreachable) | Banner, persistent | `offline · retrying in 4s · Ctrl-R now` | Cached content stays readable; the composer accepts text and queues it |
| **Reconnecting** | Same banner, different text | `reconnecting · attempt 3 · next in 8s` | Same as offline |
| **Logged out** | Banner, `danger` | `this account was logged out on the phone · Ctrl-L to pair again` | Everything cached stays visible, greyed |
| **Permission denied** | Inside the dialog that asked, plus a toast | `only admins can add members here` | The dialog stays open with the control disabled and the reason under it |
| **Rate limited / pacing** | Status bar right slot, and on the composer's own row | `pacing · 2 queued · next in 6s` | Messages already sent show their tick state; queued ones show `queued` |

### 6.2 Rules

1. **One announcement per cause.** If three chats fail to load, the status bar says `couldn't load 3 chats` once, not three toasts.
2. **Announcements expire or clear on success.** Nothing stays in the status bar after the thing it described succeeded.
3. **Spinners are expensive and rarely worth it.** A progress indicator is text plus an 8-frame glyph cycle, advanced only while something is genuinely in flight, at 12 frames per second, drawn in the status bar only. No spinner ever appears inside a list or a bubble.
4. **Errors keep the data.** A failed refresh never empties a pane that had content.
5. **The toast stack is three deep, one line each, four seconds,** bottom-right of the list pane, `raised` background. Destructive confirmations never use toasts; they use dialogs.

---

## 7. Overlays, dialogs, toasts

### 7.1 Overlay rules

- **One overlay at a time.** Opening a second one replaces the first, except a confirmation, which stacks over its parent and is the only overlay allowed to do so.
- Overlays are centred, framed in `line`, `raised` background, sized as a fraction of the terminal with a minimum and a maximum (each screen says which).
- The pane behind an overlay dims: its text drops to `dim` and its accent to `accent_dim`. It does not scroll, and it does not receive keys.
- `Esc` closes any overlay. There is no overlay that requires a mouse.

### 7.2 The overlay types

| Type | Shape | Keys |
|---|---|---|
| **Picker** (emoji, sticker, GIF, filter, label, forward target) | Framed grid or list, search line on top, `Esc` close | arrows or `j/k`, `Enter` choose, `Esc` close, `/` focus search |
| **Prompt** (one text field: rename group, jump to date, set about) | Framed, label line, input line, hint line | `Enter` submit, `Esc` cancel |
| **Confirm** | Framed, question, the exact consequence in `dim`, two buttons | `Enter` confirm, `Esc` cancel, `y`/`n` |
| **Menu** (message actions, chat actions) | Unframed list anchored at the row, `raised` background | `j/k`, `Enter`, `Esc` |
| **Viewer** (image, document preview, poll results) | Full screen minus status bar | `Esc` close, `o` open external, `+`/`-` zoom where applicable |
| **Call** | Full-width band at the top of the frame, not modal | `Ctrl-A` answer, `Ctrl-D` decline, `Esc` dismiss |

### 7.3 Confirmations

Anything that destroys or sends on someone else's behalf gets a confirm dialog naming the object and the consequence in the user's terms:

```
┌ Delete for everyone? ───────────────────────┐
│ This removes it for everyone in "Team".     │
│ They see "You deleted this message".        │
│                                             │
│            [ delete ]      [ cancel ]       │
└─────────────────────────────────────────────┘
```

Confirm dialogs are required for: revoke, delete for me, delete chat, leave group, remove member, demote admin, block, clear chat history, log out an account, delete a device slot.

### 7.4 Toasts

Three maximum, oldest dropped first, one line, never modal, never the only place a destructive result is reported. They carry: send failures, media failures, copy confirmations, "muted for 8 hours", "pinned". They do not carry: anything the status bar already says.

---

## 8. Keys

### 8.1 Priority

When a key could mean two things, this order decides, first match wins:

1. **Modal overlay.** If an overlay is open, it owns every key except `Ctrl-Q`.
2. **Text capture.** If the composer or a search field has focus, printable keys insert text. `Esc` leaves capture. `Enter` sends or submits.
3. **Pane-local bindings.** The focused pane's table in section 8.3.
4. **Global bindings.** Section 8.2.

Two consequences worth writing down:

- No global binding is a bare printable character except `Esc`, `Tab`, and `?`. Everything else global is `Ctrl`-modified, so it can never collide with typing.
- There is **no letter type-ahead** in the chat list. `q` quits, so letters are not safe for jump-to-name. Jumping by name is `/` (filter) or `Ctrl-K` (quick switch), both of which are instant and local.

### 8.2 Global

| Key | Action | Notes |
|---|---|---|
| `Esc` | Back one level: close overlay, leave composer, cancel reply, close info, else collapse thread to list | Never quits |
| `Tab` / `Shift-Tab` | Next / previous pane | Skips panes that are hidden |
| `Ctrl-Q` | Quit Joney | Confirm only if a draft or an unsent queue exists |
| `Ctrl-K` | Quick switch: chats and contacts by name | Overlay, instant from local store |
| `Ctrl-F` | Search in the current context | Thread: in-conversation. List: chat filter. Channels: channel search |
| `Ctrl-Shift-F` | Global message search | Section 10.6 |
| `Ctrl-N` | New chat by number | Prompt |
| `Ctrl-R` | Retry the last failed thing, or reconnect if offline | The one key that always recovers |
| `Ctrl-J` | Jump to date or message | Prompt |
| `Ctrl-L` | Diagnostics panel | Section 10.23 |
| `Ctrl-,` | Settings | Section 10.20 |
| `Ctrl-1`..`Ctrl-4` | Rail: chats, channels, calls, settings | Works even when the rail is hidden |
| `Ctrl-Left` / `Ctrl-Right` | Narrow / widen the focused pane | List and info only |
| `?` | Keyboard help overlay, generated from the same table the app uses | Never a stale document |
| `Ctrl-C` | Copy the selected message text, else the focused row's name | Same as `y` in the thread |

### 8.3 Chat list

| Key | Action |
|---|---|
| `j` / `k` | Next / previous chat |
| `Ctrl-D` / `Ctrl-U` | Half page down / up |
| `g` / `G` | First / last chat |
| `Enter` | Open chat, focus thread |
| `/` or `Ctrl-F` | Filter the list (local, instant) |
| `1`..`5` | Filter: All, Unread, Groups, Favourites, Labels menu |
| `p` | Pin / unpin (local, see 3.2) |
| `m` | Mute menu: 8 hours, 1 week, always, unmute |
| `a` | Archive / unarchive |
| `u` | Mark unread |
| `Shift-U` | Mark read |
| `l` | Labels menu for this chat |
| `i` | Open info pane |
| `Delete` | Delete chat (confirm) |
| `Ctrl-O` | Open the chat in a new... nothing. Reserved, unbound. |

Filters are visible as a single row of chips at the top of the list, `accent` on the active one, with counts where the daemon has them.

### 8.4 Thread

| Key | Action |
|---|---|
| `j` / `k` | Move the message cursor down / up |
| `Ctrl-D` / `Ctrl-U` | Half page |
| `g` / `G` | Oldest loaded / newest |
| `PageUp` at the top | Load older (shows `loading older…` in the status bar) |
| `Enter` | Open: media viewer for media, action menu for text, results for a poll, thread for a reply |
| `r` | Reply, focus composer with quote context |
| `e` | React: quick row of 6 recent emoji, `Ctrl-E` for the full picker |
| `f` | Forward: chat picker |
| `s` | Star / unstar (local) |
| `E` | Edit, only when `from_me` and under 15 minutes; otherwise the key explains why in the status bar |
| `d` | Delete menu: for me, for everyone (confirm) |
| `i` | Message info: sender, time, id, delivery, edits |
| `o` | Open media in the OS viewer, or the document in the OS handler |
| `y` | Copy message text |
| `j` / `k` with a jump target | - |
| `Ctrl-J` | Jump to date |

The message cursor is a `raised` background on the whole row plus an `accent` 1-column marker at the pane's left edge. There is always a cursor once the thread has focus; the newest message is selected when a chat opens.

### 8.5 Composer

| Key | Action |
|---|---|
| `i` or `Enter` (with the thread focused and nothing selected but the newest) | Focus the composer |
| `Enter` | Send |
| `Ctrl-J` | New line (this is why `Enter` can send; `Ctrl-J` sends LF, `Enter` sends CR) |
| `Esc` | Cancel reply context if any, else leave the composer, keeping the draft |
| `Ctrl-E` | Emoji picker |
| `Ctrl-S` | Sticker picker |
| `Ctrl-G` | GIF picker |
| `Ctrl-O` | Attach: file browser |
| `Ctrl-R` | Voice note: start, then `Enter` sends, `Esc` cancels |
| `Ctrl-V` | Paste. A pasted image becomes an attachment; a pasted URL offers a link preview |
| `Up` when the composer is empty | Edit the last message you sent |
| `@` | Mention autocomplete in a group |
| `:` | Emoji autocomplete by shortcode |

Send is optimistic: the message appears immediately with `◌` in `dim` and becomes `✓` on `SendResult`. A failure turns the row `danger`, keeps the text, and puts `not sent · Enter to retry` in the status bar.

### 8.6 Forbidden

Do not bind: `Ctrl-Z`, `Ctrl-S` outside the composer, `Ctrl-D` outside lists (it means EOF to some terminals), or anything to bare letters in the thread other than the table above. Do not add a vim-style command line. Do not require a mouse for anything, ever.

---

## 9. The performance contract

The UI is the only thing that decodes and draws. The budgets are:

| Budget | Target | Measured how |
|---|---|---|
| Idle resident memory, 1 chat open, 200 messages | ≤ 45 MB | RSS after 60 s idle |
| 5,000 messages loaded in the open chat | ≤ 120 MB | RSS |
| Keypress to frame | ≤ 16 ms | 99th percentile, 5,000-message chat |
| Open a cached chat | ≤ 150 ms | From keypress to first frame with content |
| Open an uncached chat | ≤ 400 ms | Network round trip included |
| Idle CPU | < 1% | 60 s average with no events |
| Scrolling 5,000 messages | no frame over 16 ms | Sustained `j`/`k` |

### 9.1 The boundaries, stated so they cannot be quietly crossed

**Rendering.** Only visible rows are laid out and drawn. The thread keeps a line index for the loaded window, not a rendered buffer: message to first line, message to line count. Scroll position is a line number, not a message number. A message is wrapped only when it enters the visible window, and its wrapped line count is cached for as long as it stays within 200 lines of the viewport.

**Never** do any of these:

- Wrap every message in the chat to compute scroll height. Height comes from the index.
- Keep a `Vec<Line>` per message for the whole chat. That is the single most common way to turn 40 MB into 400 MB.
- Clone message bodies into the view layer. The view holds ids and borrows.
- Re-measure strings per frame. Measure once, cache the measurement with the message.

**Media.** Decode on demand, at display size, and cull.

- Images render as half-blocks: each cell is two vertical pixels, so a 40x12 cell image is decoded at 80x24 pixels. **Decode at the target size, never decode full resolution and scale.** A 4,000 px photo must never exist in memory.
- A decoded image is stored as the cell grid (a `Vec<(char, fg, bg)>` per row) plus its size, in an LRU capped at 24 MB and 64 entries. Scrolling it off screen by more than one screen height releases it. Scrolling back re-decodes; that is cheaper than holding it.
- Thumbnails: only when the daemon already has one. Never fetch a thumbnail to draw a list row.
- Video: never decoded. Show a poster frame if one exists, else a placeholder tile with duration and a `▶`. `o` opens the OS player.
- Stickers: first frame only. Animated stickers animate only while the cursor is on them, at 8 fps, one at a time.
- Voice and audio: playback is the daemon's job, not the UI's. The UI draws the waveform from the cached amplitude array (32 bars, computed once by the daemon) and a progress line.

**History.** Nothing is loaded until it is asked for.

- Opening a chat loads the newest 50 messages. `PageUp` at the top requests 50 more. There is no "load all", no prefetch of the next page, and no background sync of chats the user has not opened.
- Jump to date loads one page around the target and reports `loaded 50 messages around 12 Dec` in the status bar.
- The daemon may hold more in its store than the UI has; the UI asks for a window and holds a window (cap: 5,000 messages, oldest dropped first).

**Chat list previews.** Fetched per visible row only, one request each, cached permanently, at most 4 in flight. A row that has never been visible has no preview and shows only its time. This is deliberate: it is 30 requests on a screen, not 300.

**Avatars.** Fetched per visible contact row only, cached on disk as a 32x32 RGB blob (3 KB), never as a full image. Groups and channels never fetch.

**Events.** Applied to the in-memory store and the line index incrementally. A new message at the bottom does not reindex the chat; a deletion marks the line range dirty and reindexes from that point.

**Timers.** One timer at 12 fps, running only while something is in flight (a spinner, a progress bar, an animation). No timer when idle. No per-widget timers.

---
## 10. The screens

Each screen below gives its purpose, its regions with sizes, every state it can be in, the keys inside it, and the data it needs. Keys listed here are in addition to the global table in 8.2.

### 10.1 Boot and connect

**Purpose.** Get from "process started" to "logged in and reading". Most of the time this screen is invisible because the daemon is already connected.

**Regions.** Full frame, centred block 40 columns wide, 6 rows:

```
        JONEY
        connecting to the bridge…
        ● bridge ok · ● session ok · ○ account
        Ctrl-L diagnostics · Ctrl-Q quit
```

**States.**

| State | Shows |
|---|---|
| Starting daemon | `starting joney…` and the version |
| Bridge unreachable | `can't reach the bridge at 127.0.0.1:3000`, the exact address, and `Ctrl-R retry · Ctrl-, change address` |
| Bridge ok, no account | Moves straight to 10.2 |
| Bridge ok, account logged out | `account logged out · Ctrl-L to pair again`, cached data readable behind it |
| Bridge ok, account connected | Skips this screen entirely, opens the chat list |
| Bridge ok, account restricted | `this account is restricted by WhatsApp · sending disabled until <time>` from `device.reachout_timelock` |
| Bridge ok, account banned | `this account was banned by WhatsApp` from `device.temporary_ban`, with the reason and nothing else actionable |

**Keys.** `Ctrl-R` retry, `Ctrl-,` change bridge address, `Ctrl-L` diagnostics, `Ctrl-Q` quit.

**Data.** `GET /app/info` (version, `statics_require_auth`, media size limits, `ws_events`), `GET /devices`, `GET /devices/{id}/status` (`is_connected`, `is_logged_in`, `jid`, `is_business`).

**Gaps.** None. This screen is the honest face of everything the bridge cannot tell us.

### 10.2 Pairing and login

**Purpose.** Pair a new account or re-pair an existing one, by QR or by phone code.

**Regions.** Two columns at ≥ 96 columns wide, stacked below. Left: instructions, 40 columns. Right: the QR or the code.

```
┌ Pair this device ───────────────────────────────────────────┐
│ On your phone: WhatsApp → Settings → Linked devices →       │
│ Link a device, then scan this code.                         │
│                                                             │
│        █▀▀▀▀▀█ ▄▀▄ █▀▀▀▀▀█        code refreshes in 18s    │
│        █ ███ █ ▀▀▄ █ ███ █                                 │
│        █▄▄▄▄▄█ █▀█ █▄▄▄▄▄█        [ p ] pair with a code    │
│                                                             │
│  waiting for scan…  Esc cancel                              │
└─────────────────────────────────────────────────────────────┘
```

The QR is drawn with half blocks from the bridge's QR PNG (`qr_link`), decoded once at 33x33 modules and rendered at 2 cells per module, so it is scannable. It is re-fetched when `qr_duration` expires (default 30 s) and the countdown is shown.

**States.**

| State | Shows |
|---|---|
| Loading QR | `getting a code…` |
| QR ready | The code and a countdown |
| QR expired | The code is replaced in place; a one-line note `code refreshed` in the status bar, no toast |
| Waiting for scan | `waiting for scan…` and the countdown |
| Pairing code ready | `ABCD-1234`, the phone number it is for, and `enter this on your phone` |
| Pairing accepted | `paired as +91 …` and a 1 s hold before moving on |
| Rejected / expired code | `that code expired · p for a new one` |
| Bridge cannot draw a QR | `the bridge didn't return a QR image` plus the URL it tried, and `p` for code pairing |

**Keys.** `p` pair with a phone number (prompt, digits with country code), `r` refresh, `Esc` cancel and return to the account list, `Ctrl-Q` quit.

**Data.** `GET /devices/{id}/login` (`qr_link`, `qr_duration`), `POST /devices/{id}/login/code` (`pair_code`), `device.paired` event, `GET /devices/{id}/status`.

**Gaps.** Passkey pairing exists in the bridge (`/devices/{id}/passkey*`); it needs a WebAuthn assertion the terminal cannot produce. The screen says `passkey pairing needs a browser` and offers QR instead.

### 10.3 Accounts

**Purpose.** Joney can hold several WhatsApp accounts because the bridge holds several device slots. This is where you switch or add.

**Regions.** A list in the middle 60 columns: one row per account, 2 lines each. Line 1: display name and phone. Line 2: state, bridge slot id, unread total.

**States.**

| State | Shows |
|---|---|
| One account | The screen is skipped; the rail shows a single avatar tile |
| Several accounts | The list, active one marked `accent` |
| A slot that was never paired | `not paired · Enter to pair` |
| A slot whose session died | `logged out · Enter to re-pair`, cached data still readable |
| Bridge unreachable | The list from the local cache, dimmed, banner above |

**Keys.** `j/k`, `Enter` switch to this account (the whole UI reloads from that account's store), `n` add an account (creates a slot, goes to 10.2), `Delete` remove the slot (confirm, says the session is destroyed), `r` reconnect, `l` log out (confirm).

**Data.** `GET /devices`, `GET /devices/{id}/status`, `POST /devices`, `DELETE /devices/{id}`, `POST /devices/{id}/logout`, `POST /devices/{id}/reconnect`.

**Gaps.** These are bridge slots, not WhatsApp's linked-devices list. The screen is titled "Accounts" and says `these are the accounts joney holds, not the devices linked to your phone` in one `dim` line at the bottom.

### 10.4 Chat list

**Purpose.** The home screen. Everything starts here.

**Regions.**

```
┌─────┬──────────────────────────────────┐
│  ●  │ [all] [unread 4] [groups] [+]    │  filter chips, 1 row
│  ▸  │ ──────────────────────────────── │  divider
│     │ ⚑ Design crew            9:41 pm │  row: name left, time right
│  #  │   rahul: shipped the build  ● 2  │  preview line, dim, unread badge
│     │ ──────────────────────────────── │
│  ☎  │ Rachael                  9:38 pm │
│     │   ✓✓ voice note 0:12             │
│     │                                  │
│  ⚙  │                                  │
└─────┴──────────────────────────────────┘
```

Row plan, 2 lines, fixed:

- Line 1: `⚑` if pinned, name (truncated with `…`), spacer, time (`dim`, 8 columns right-aligned).
- Line 2: `✓✓` for own last message, `sender: ` prefix in groups only, preview text (`dim`), spacer, unread badge (`accent`, count or `•`).
- Presence dot (`●` `○` `◐`) sits immediately before the name for DMs, and only when presence is enabled.
- Muted chats: the time and badge render in `faint` and the badge loses its fill.
- Archived: not in the main list; the `+` chip opens them, or `a` moves a chat there.

**States.**

| State | Shows |
|---|---|
| Loading | Empty rows, `loading chats…` in the status bar |
| Empty | `no chats yet` / `Ctrl-N to start one` |
| No results (filtered) | `no chats match "rahul"` / `esc to clear` |
| Offline | Cached list, banner, previews already fetched stay |
| Reconnecting | Same, different banner text |
| Preview not yet fetched | Line 2 shows only the tick state; nothing else. No placeholder text, no shimmer |
| Error loading | Keeps the cached list, toast, `Ctrl-R` |

**Keys.** Section 8.3. Plus `Space` opens the action menu for the selected chat.

**Data.** `GET /chats` (`jid`, `name`, `last_message_time`, `archived`, `ephemeral_expiration`, `labels`), `GET /labels` for filters and the built-in Unread/Groups/Favourites lists, `GET /chat/{jid}/messages?limit=1` for previews, `GET /user/avatar?phone=` for DM avatars when the avatar column is on.

**Gaps.** Preview, unread count, pinned and muted state are all local or fetched per row, as 3.2 says. Sorting is client-side: pinned first, then `last_message_at` descending. The bridge returns chats already ordered by `last_message_time` desc, which the UI must not trust for the pinned group.

### 10.5 Conversation

**Purpose.** Read and act on one chat.

**Regions.**

```
┌──────────────────────────────────────────────────────────────┐
│ Design crew  12 members  ● 3 online        ⌦  ⚑        i     │  header, 1 row
│ ──────────────────────────────────────────────────────────── │
│                    Today 24 December                         │  date divider, centred, dim
│                                                              │
│  rahul  9:38 pm                                              │  sender line, groups only
│  shipped the build                                           │  body, wrapped
│  ✓✓                                                          │  receipt, own only, right
│  ┌─────────────────────────────────────────────────────────┐ │
│  │ rahul  you said: send me the logs                        │ │  quote block, 1..3 lines
│  │ here they are                                            │ │
│  └─────────────────────────────────────────────────────────┘ │
│  👍 2  ❤️ 1                                                  │  reactions, dim
└──────────────────────────────────────────────────────────────┘
  composer: reply bar (optional) + input + hint line
```

- **Header.** Chat name, member or subscriber count for groups and channels, presence summary for DMs, mute and pin glyphs, `i` hint at the right edge. 1 row, `line` divider under.
- **Date dividers.** Centred, `dim`, 1 row, only where the day changes.
- **Sender lines.** Groups and channels only, 1 row, before the first message of a run.
- **Message grouping.** Consecutive messages from the same sender within 5 minutes share one sender line and one time, shown at the end of the run. A message that is a reply, has a different type, or is more than 5 minutes later breaks the run.
- **Own messages.** No sender line. Body aligned to the left like everyone else (a terminal is not a phone), but with `bubble_self` background and the receipt line right-aligned under the run. Right-aligning text in a terminal makes long messages unreadable; the background does the work instead.
- **Body rendering per kind.** text: wrapped, up to 12 lines then `… 4 more lines · Enter to expand`. image/video/gif: half-block tile 40x12 cells max, caption under. sticker: 16x8 tile, no caption. voice: `▁▂▅▃▂` waveform, duration, `▶`. audio: filename, duration, `▶`. document: filename, size, `↓`. location: name, coordinates, `Enter` for a text map. contact: name, phone, `Enter` to message. poll: question, options with bars, vote count. system: centred `dim` line, no bubble. call: `☎ missed voice call` as a system line, with duration when known.
- **Quote block.** 1 to 3 lines, `│` bar in `accent_dim`, sender name then the quoted body in `dim`.
- **Reactions.** One line under the message: emoji and count, `dim`, `accent` when the account is among the reactors.
- **Edited.** `(edited)` in `faint` after the body.
- **Revoked.** `You deleted this message` / `This message was deleted` in `faint` italic-ish (use `dim`), the row stays in place.

**States.**

| State | Shows |
|---|---|
| Loading (cached exists) | Content, `syncing…` in the status bar |
| Loading (nothing cached) | Empty pane, `loading messages…` |
| Empty chat | `no messages yet` / `say something` and the composer focused |
| Offline | Cached messages, banner, composer still accepts and queues |
| Reconnecting | Same, banner with attempt count |
| Load older in flight | `loading older…` in the status bar; no row inserted |
| Load older failed | Toast `couldn't load older messages`, `Ctrl-R` retries |
| Media failed | The tile becomes `couldn't load · r to retry` inside the message, not a toast |
| Message not found (jump target) | `that message isn't in this chat any more` toast |
| No permission (announcement group, not admin) | Composer replaced by `only admins can post here` |

**Keys.** Section 8.4.

**Data.** `GET /chat/{jid}/messages?limit=50&offset=0` (returns newest-first; the UI reverses for display), `POST /chat/{jid}/history` for older, `POST /chat/{jid}/read`, `POST /message/{id}/read`, `POST /message/{id}/played`, `GET /message/{id}/download`, `POST /send/chat-presence` for typing.

**Gaps.** Ticks before any `message.ack` event are `sent` only. Edits made before Joney's first run are unmarked. `message.deleted` (deleted for me) removes the row entirely rather than leaving a tombstone, because that is what it means.

### 10.6 Search

**Two modes, one visual language, different scope.**

**In-conversation (`Ctrl-F` in the thread).** A search line appears under the header, the thread filters to matching messages with the term highlighted in `accent`, and `n`/`N` move between matches, scrolling to each. Count in the line: `3 of 12`. Esc clears and restores the unfiltered thread. Data: `GET /chat/{jid}/messages?search=<term>` (server-side, so it reaches beyond the loaded window), plus local filtering of the loaded window for instant feedback while the request is in flight.

**Global (`Ctrl-Shift-F`).** A full-pane overlay: query line, then results grouped by chat.

```
┌ Search all chats ────────────────────────────────────────────┐
│ invoice                                                      │
│ ──────────────────────────────────────────────────────────── │
│ Design crew                                            2 hits │
│   rahul  12 Dec  the invoice is attached                     │
│   me     12 Dec  sent the invoice to accounts                │
│ Accounts                                               1 hit  │
│   priya  9 Dec   invoice paid, thanks                        │
│ ──────────────────────────────────────────────────────────── │
│ searching 40 chats · 12 done · esc to close                  │
└──────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Idle | `type to search` and the scope line |
| Searching | Results stream in as chats are queried; the footer counts progress |
| No results | `nothing matches "invoice"` / `searched 40 chats · Ctrl-Shift-F to widen to 200` |
| Partial (some chats failed) | `searched 38 of 40 · 2 chats unreachable`, results shown anyway |
| Offline | `global search needs a connection` and in-conversation search still works on the loaded window |

**Keys.** `Enter` jump to the message in its chat, `j/k` move, `Tab` switch between hit groups, `Esc` close.

**Data.** `GET /chats?search=` for names, `GET /chat/{jid}/messages?search=` per chat, fan-out 6 at a time, cancellable on keystroke (debounced 250 ms).

**Gaps.** There is no global message search endpoint, so this is bounded fan-out and says so. Results are newest-first within each chat, and chats are queried most-recently-active first.

---
### 10.7 Composer

**Purpose.** Everything about writing and sending.

**Regions.** Pinned to the bottom of the thread, 3 rows when idle and up to 8 when the text grows.

```
│ reply to rahul: send me the logs                      ⌫ cancel │  reply bar, only with context
│ rahul: shipped the build, here are the logs▌                    │  input, grows to 5 lines
│ enter send · ctrl-j newline · @ mention · ctrl-e emoji          │  hint line, dim
```

- **Reply bar.** 1 row, `accent_dim`, shows `reply to <name>: <first 40 chars>`, `⌫` or `Esc` cancels it.
- **Input.** Wraps at the pane width. Grows one row per line up to 5 rows, then scrolls internally. The cursor is the terminal cursor, at the insertion point.
- **Hint line.** Contextual: default is the send/newline hint; in edit mode it is `editing · enter save · esc cancel`; with a pending attachment it is `1 attachment · enter send · ctrl-o add another · esc remove`.
- **Edit mode.** Editing a message replaces the input content, the reply bar becomes `editing your message`, and the original message is dimmed in the thread with a marker.

**States.**

| State | Shows |
|---|---|
| Empty | Placeholder in `faint`: `message <chat name>` |
| Draft restored | The draft text, and `draft restored` in the status bar once |
| Sending | Message already in the thread with `◌`; input cleared immediately |
| Queued (offline or pacing) | `queued · sends when connected` in the status bar, count on the right |
| Send failed | The row turns `danger`, the input is refilled only if the user asks with `Enter` on the failed row |
| Too long | `WhatsApp's limit is 65,536 characters` and the counter appears at 60,000 |
| Attachment too big | `that file is 68 MB, the bridge's limit is 50 MB` from `/app/info` |
| Not allowed | Announcement group and not admin: input replaced by `only admins can post here` |
| Rate limited | `pacing · next in 6s` right-aligned, input stays usable, messages queue |

**Keys.** Section 8.5.

**Data.** `POST /send/message` (`message`, `reply_message_id`, `mentions[]`, `duration`), `POST /send/chat-presence` for typing, `/app/info` for limits, 429 `ErrorSendLimited` for pacing.

**Gaps.** There is no delivery guarantee beyond what `message.ack` reports; a queued message that fails after a reconnect is reported once, not retried silently.

### 10.8 Emoji, sticker and GIF pickers

**One overlay type, three datasets.**

**Emoji (`Ctrl-E` or `:` shortcode).** 8 columns of emoji at 2 cells each, 6 rows visible, a search line, and a recent row of 8 on top. `j/k` move by row, `h/l` by cell, `Enter` insert at the cursor, `Tab` cycles category, `Esc` close. Search accepts `:fire` and plain words (`fire`, `laugh`) against a bundled name table. The table ships in the binary, roughly 1,800 emoji, no network.

**Sticker (`Ctrl-S`).** A grid of stickers seen in this chat and in recent chats, 4 per row, each 8x4 cells. First frame only. `Enter` sends immediately (stickers are not captioned). A `+` tile opens the file browser filtered to `.webp`, `.png`, `.jpg`, `.gif`; the bridge converts on send.

**GIF (`Ctrl-G`).** The bridge has no GIF search. The picker is therefore a **library**, not a search: GIFs previously sent or received in this chat and in recent chats, plus files from disk. A footer line states this plainly: `gifs come from your own history and files · whatsapp's gif search isn't in the bridge`. Selecting one sends the file through `/send/video`; the footer also says it will arrive as a looping video.

**States.** Loading (sticker grid first paint): empty grid, status bar `loading stickers…`. Empty: `no stickers in this chat yet` / `+ to send one`. Error: toast, grid keeps what it had.

**Data.** `POST /send/sticker`, `POST /send/video`, `/app/info` limits.

### 10.9 Attach and file browser

**Purpose.** Sending a file, image, video or document.

**Regions.** The file browser is a full overlay: 3 columns at ≥ 100 wide (path, entries, preview), 1 column below.

- Path line at the top, editable, with `~` expansion and Tab completion.
- Entries: directories first, then files. Each row: glyph by type, name, size, modified date in 12-hour form.
- Preview column: for an image, the half-block tile; for text, the first 12 lines; for anything else, size, type, and nothing else.

**States.** Loading a directory (fast, local): no announcement under 100 ms, `reading…` in the status bar beyond that. Permission denied: `can't read that folder` in the path line, previous directory kept. Empty folder: `empty`. Selected file too large: the confirm says so before sending.

**Flow.** `Enter` on a file opens a small confirm strip under the browser: `send report.pdf (2.1 MB) as a document · ctrl-o to add another · enter to send`. Images get a caption field; documents do not. `Enter` on a directory descends.

**Keys.** `j/k`, `h` up a directory, `l` or `Enter` into, `/` filter, `Space` select multiple (up to 10), `Enter` send, `Esc` close.

**Data.** `POST /send/file`, `/send/image`, `/send/video`, each multipart with `caption`, `reply_message_id`, `view_once` where the bridge supports it.

### 10.10 Voice notes

**Record.** `Ctrl-R` in the composer starts recording: the composer's hint line becomes a recording strip with a live level meter (8 cells, 8 fps, only while recording), the elapsed time, and `enter send · esc cancel · ctrl-r stop`.

- Minimum duration 1 s; under that, `too short` and nothing is sent.
- Maximum from `/app/info`'s `max_file_size`; the strip warns at 80% of it.
- On send: the daemon posts the file with `ptt=true`, which needs ffmpeg on the bridge host. If the bridge reports the transcode is unavailable, the strip says `the bridge can't transcode voice notes · send as audio file?` and `Enter` sends it as a normal audio file.

**Playback.** `Enter` on a voice note starts it: the waveform fills left to right in `accent`, the duration counts down, `Space` pauses, `Esc` stops. Playing sends `POST /message/{id}/played` once, which is what turns the blue mic into a played receipt for the sender. Only one audio plays at a time; starting another stops the first.

**States.** Recording, too short, transcoding, uploading (`uploading 40%`), playing, paused, played, unavailable (expired media: `this voice note expired`).

**Data.** `POST /send/audio` with `ptt=true`, `POST /message/{id}/download`, `POST /message/{id}/played`.

### 10.11 Media viewer

**Purpose.** Looking at one thing properly.

**Image.** Full pane minus status bar. The image is drawn as large as fits, preserving aspect ratio, at 2 pixels per cell. `+`/`-` step through three zoom buckets (fit, 1x cells, 2x cells), each a separate decode at that bucket's size and each cached separately. `o` opens the original in the OS viewer. Caption, sender, and time in the status bar.

**Video.** No playback. Poster frame if present, duration, size, `o` opens the OS player, `y` copies the path.

**Document.** Metadata block (name, type, size, sender, time) and, when the daemon has text extraction for text-ish types, the first 200 lines in a scrollable pane. `o` opens it, `y` copies the path, `s` saves it to a chosen directory.

**Location.** No map tiles. Name, address, coordinates, and `o` opens the coordinates in the OS map handler.

**Contact.** Name, phone, and `Enter` opens a chat with them (`GET /user/check` first; if not on WhatsApp, say so).

**States.** Downloading (`downloading 62%` in the status bar, the pane shows the placeholder tile), failed (`couldn't download · r to retry`), expired (`this media is no longer available`), unsupported (`can't preview this type · o to open it`).

**Data.** `GET /message/{id}/download` returns `file_url` under `/statics`; the daemon fetches and caches it, the UI reads the local path.

### 10.12 Message actions and message info

**Actions.** `Space` on a message, or `Enter` on a text message, opens a menu anchored to the row:

```
│ react        e
│ reply        r
│ forward      f
│ star         s
│ copy         y
│ edit         E     (own, under 15 min)
│ delete       d
│ info         i
```

Unavailable actions are present but `faint` with the reason in the status bar on selection (`edit window closed`). Destructive actions route through a confirm (7.3).

**Info.** An overlay, 50 columns: sender name and JID, time in full, message id (copyable with `y`), delivery state for own messages with the time of each receipt, edit history when the daemon has it (old text in `dim`, newest first), and whether it is starred locally.

**Data.** `POST /message/{id}/reaction`, `/star`, `/unstar`, `/forward`, `/update`, `/revoke`, `/delete`.

### 10.13 Polls

**Create.** `Ctrl-P` in the composer (when the input is empty) opens a poll dialog: question line, 2 to 12 option lines (`Enter` adds an option, `Backspace` on an empty option removes it), `max answers` stepper, `Ctrl-Enter` sends. Minimum two non-empty options.

**Vote.** `Enter` on a poll opens it: question, options as rows with a bar (`▇` fill in `accent`), count and percentage, `x` toggles a vote, `Enter` submits (or withdraws if all are deselected), `Esc` closes. `max_answers` is enforced in the UI before the request, with `you can pick 2` in the hint line.

**Results.** Always visible on the message itself as bars, not a separate screen. Voter names load only when the poll is opened, and only if the bridge returns them.

**States.** No votes yet (`no votes yet`), closed poll (`poll closed`), vote failed (`couldn't record that vote` toast, selection reverted), own poll with no permission to see counts (bars show counts only, which is what the bridge gives).

**Data.** `POST /send/poll` (`question`, `options[]`, `max_answer`), `POST /message/{id}/poll-vote` (`options[]`, empty to withdraw), poll objects on `message` events.

---
### 10.14 Contact info

**Purpose.** Who am I talking to.

**Regions.** The info pane, 34 columns.

```
┌────────────────────────────────┐
│           ▛▀▀▀▜                │  avatar tile 8x4, or initials
│           ▙▄▄▄▟                │
│          Rachael               │  name, centred
│         +91 98765 43210        │  phone, dim, centred
│ ────────────────────────────── │
│ about                          │
│   building things              │
│ ────────────────────────────── │
│ ● online                       │
│ business account               │
│ ────────────────────────────── │
│ m  message                     │
│ c  voice call          (beta)  │
│ b  block                       │
│ l  add to label                │
│ x  clear chat                  │
└────────────────────────────────┘
```

**States.** Loading (`loading…` in the status bar, pane shows the name from the chat row immediately). No about (`no about`). No avatar (`initials`). Blocked (`blocked · b to unblock` in `danger`). Not on WhatsApp (`not on whatsapp` where the presence line is). Business (`business account` and a `view profile` action when `GET /user/business-profile` returns data).

**Keys.** `m` message, `c` call, `b` block/unblock (confirm), `l` labels, `x` clear chat (confirm), `y` copy number, `Esc` close.

**Data.** `GET /user/info?phone=`, `GET /user/avatar?phone=`, `GET /user/check`, `GET /user/business-profile`, `POST /user/block`, `POST /user/unblock`.

**Gaps.** No "common groups" endpoint, so that section of WhatsApp Web is absent rather than empty. Say nothing about it rather than showing a broken box.

### 10.15 Group info and management

**Purpose.** Everything about a group.

**Regions.** The info pane, 34 columns, or a full screen when the pane is narrow.

```
┌────────────────────────────────┐
│           ▛▀▀▜                 │
│           ▙▄▄▟                 │  group tile: initials, no photo available
│        Design crew             │
│     12 members · 2 admins      │
│ ────────────────────────────── │
│ topic                          │
│   weekly planning, thursdays   │
│ ────────────────────────────── │
│ ⌦ muted until 9:41 pm    ⚑ pin │
│ disappearing: 24 hours         │
│ invite link          copy      │
│ ────────────────────────────── │
│ admins                         │
│   ★ rahul                      │
│   ★ priya                      │
│ members                        │
│   ananya                       │
│   dev                          │
│   … 8 more                     │
│ ────────────────────────────── │
│ a add · r remove · p promote   │
│ d demote · e edit · L leave    │
└────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Loading | Names and counts from the chat row, `loading members…` in the status bar |
| Empty topic | `no topic` / `e to add one` |
| No invite link (admin only) | `only admins can get the link` |
| Pending join requests | A `3 waiting` row in `warn`, `Enter` to review |
| Not a member any more | `you're no longer in this group` and the pane becomes read-only |
| Action denied | The action's own line reports it: `only admins can remove members` |
| Action failed | Toast with the bridge's message |

**Keys.** `a` add members (contact picker, multi-select), `r` remove (confirm), `p` promote, `d` demote, `e` edit menu (name, topic, photo), `L` leave (confirm, warns that history stays on the phone), `i` invite link (shows and copies), `j` join requests, `s` settings menu (locked, announce, member add mode, join approval, disappearing timer), `Esc` close.

**Data.** `GET /group/info` (`name`, `topic`, `participant_count`, `admin_count`, `is_locked`, `is_announce`, `is_ephemeral`, `disappearing_timer`, `is_join_approval_required`, `member_add_mode`, `is_parent`, `linked_parent_jid`), `GET /group/participants`, `POST /group/participants` (`send_invite`), `/group/participants/remove`, `/promote`, `/demote`, `/group/info-from-link`, `/group/invite-link`, `/group/leave`, `/group/name`, `/group/topic`, `/group/photo`, `/group/locked`, `/group/announce`, `/group/member-add-mode`, `/group/join-approval`, `/group/participant-requests*`, `/group/participants/export`.

**Gaps.** Group photo cannot be read, so the tile is initials. Participant display names can be missing for LID-only members; show the phone digits when known, else `member` plus the last 4 of the JID, never a raw `@lid`.

### 10.16 Communities

**Purpose.** Read a community: its announcement group and its sub-groups.

**Regions.** The info pane or a full screen. Parent group at the top with its name, description and member count; then `announcement` (if `is_default_sub_group` marks one), then the list of sub-groups, each openable as a chat.

**States.** Loading, empty (`this community has no groups`), not a community (`this is a normal group` and a link to 10.15), restricted (`only admins can see the member list`).

**Keys.** `j/k`, `Enter` open the group as a chat, `Esc` back.

**Data.** `GET /group/info` with `is_parent` and `linked_parent_jid`; `GET /user/my/groups` to find children.

**Gaps.** There is no community creation, no community-level admin action and no "community members" listing in the bridge. The screen is read-only and says so in one `dim` line.

### 10.17 Channels (newsletters)

**Purpose.** Following and reading channels, and finding new ones.

**Regions.** Rail section 2. The list is channels: name, subscriber count, last post time, `⌦` when muted. The thread is the channel: posts as messages, with `views_count` and `forwards_count` under each post when the account is an admin, and reaction counts as the reactions line.

**Channel info pane.** Name, description, subscriber count, verification state, invite code, mute toggle, follow/unfollow. Tile is initials.

**Find channels.** `Ctrl-F` in the channel section opens the directory: a search line, a `view` row of chips (Recommended, Trending, Popular, New, Featured), and results with name, description, subscriber count, `Enter` to open, `f` to follow. Paging uses the bridge's opaque `next_cursor`.

**States.**

| State | Shows |
|---|---|
| Loading | `loading channels…` |
| No channels | `you don't follow any channels` / `ctrl-f to find some` |
| Channel with no posts | `no posts yet` |
| Directory: needs a country | `pick at least one country` with a country multi-select |
| Directory: no results | `no channels match "football"` |
| Directory: paging | `loading more…` at the bottom of the list, not a toast |
| Followed/unfollowed | The row updates in place; no navigation |
| Muted | `⌦` and no badge |

**Keys.** `f` follow/unfollow, `m` mute, `i` info, `Enter` open, `Ctrl-F` directory, `Ctrl-R` retry.

**Data.** `GET /user/my/newsletters`, `GET /newsletter/info`, `GET /newsletter/messages` (`count`, `before`, `next_before`), `POST /newsletter/follow`, `/unfollow`, `/mute`, `/unmute`, `GET /newsletter/directory`, `GET /newsletter/message-updates`, `/newsletter/messages/{server_id}/download`.

**Gaps.** Channel posts are not in the normal chat storage, so a channel has no unread count and no previews in the list until its thread is opened. `views_count` is 0 for non-admins; show nothing rather than "0 views".

### 10.18 Status

**Purpose.** Post a status, and manage what you posted.

**Regions.** Rail section 2's sibling, reached with `Ctrl-2` then `s`, or from the rail's status item.

```
┌ Status ─────────────────────────────────────────────────────┐
│ text status                                                 │
│ ┌─────────────────────────────────────────────────────────┐ │
│ │ type your status…                                       │ │
│ └─────────────────────────────────────────────────────────┘ │
│ background  ▮ ▮ ▮ ▮ ▮ ▮    font  ▾    a attach image       │
│                                                             │
│ recent                                                      │
│   24 Dec 9:41 pm   text    "shipping day"        d delete   │
│ ─────────────────────────────────────────────────────────── │
│ viewing other people's statuses isn't available through the │
│ bridge. posting and deleting are.                           │
└─────────────────────────────────────────────────────────────┘
```

**States.** Empty (no recent posts), sending (`posting…`), posted (row appears), failed (`couldn't post · Ctrl-R`), too long (700 characters for a text status, the WhatsApp limit, enforced with a counter), media too large.

**Keys.** `Enter` post (from the text box), `a` attach an image or video, `d` delete a post (confirm), `j/k` move through recent posts, `Esc` close.

**Data.** `POST /send/message` with `phone: "status@broadcast"`, `background_color`, `text_color`, `font`; media with the reshare flag; delete via the message delete route with `status@broadcast` as the phone.

**Gaps.** Viewing others' statuses is not possible. The screen says it once, in one line, and does not pretend otherwise. No view counts for own posts, since nothing reads them.

### 10.19 Calls

**Purpose.** Incoming call handling, a call screen, and the call log. Beta, off by default.

**Incoming call.** A band across the top of the frame, not modal, `warn` background:

```
│ ☎  rahul · incoming voice call · ctrl-a answer · ctrl-d decline │
```

It persists for the ringing duration. `Ctrl-A` answers (`POST /call/answer`), `Ctrl-D` declines (`POST /call/reject`). A group call shows `group call from <group>` and offers decline only.

**Call screen.** Replaces the thread while a call is up: name, elapsed time (12-hour form is irrelevant here; use `0:42`, `12:07`), state (`ringing`, `connecting`, `in call`, `ended`), and `Ctrl-D` to hang up. Audio itself is not the UI's job; the daemon handles the media path if the beta media endpoints are used, and the screen states `audio through the bridge` when it is, `no audio path` when it is not.

**Call log.** Rail section 3: one row per call, `missed` in `danger`, `answered` in `text`, with time and duration. `Enter` calls back.

**States.** Ringing, connecting, in call, ended (`call ended · 2:14`), failed (`couldn't place the call`), unavailable (`calls need the beta call endpoints enabled`), missed while away (a toast plus a row in the log).

**Keys.** `Ctrl-A` answer, `Ctrl-D` decline or hang up, `Esc` dismiss the band, `j/k` and `Enter` in the log.

**Data.** `call.offer` / `call.accept` / `call.reject` / `call.terminate` events, `POST /call/start`, `/call/answer`, `/call/hangup`, `/call/reject`, `GET /call/status`, `GET /call/logs`.

**Gaps.** Outgoing calls are not in the log (only incoming are recorded), durations are not tracked, video is experimental, group calls cannot be started. All of that is written in the call log's footer in one line.

### 10.20 Settings

**Purpose.** Everything configurable, and the honest line between what is a Joney setting and what is a WhatsApp setting the bridge cannot change.

Rail section 4. Left column: sections. Right: the section's fields. Every field shows where it lives: `joney`, `whatsapp`, or `read-only`.

**Profile** (`whatsapp`): name (`POST /user/pushname`), about (`POST /user/about`), photo (`POST /user/avatar`, `DELETE /user/avatar`), phone and JID (read-only).

**Privacy** (`read-only`): last seen, profile photo, about, status, read receipts, group add, each shown with its current value and a `read-only through the bridge` note. No toggles that do nothing.

**Notifications** (`joney`): desktop notifications on/off, notify on: all messages / mentions only / direct only, sound, and a per-chat override that lives in the chat's action menu. Nothing here talks to WhatsApp; these are the client's own.

**Chat appearance** (`joney`): timestamp format (12-hour fixed, with an option to show seconds), date divider style, message density (compact: no blank line between runs; normal), show sender colour on names, wrap width override, glyph set (unicode / ascii for terminals with bad fonts).

**Storage** (`joney`): media cache location and size, current usage, `clear cache` (confirm, says exactly what is deleted: decoded images, downloaded media, nothing else), avatar cache size, message store size as reported by the daemon.

**Accounts** (`bridge`): the list from 10.3, plus the bridge address and the API credentials, both editable, with a `test connection` action.

**Presence** (`whatsapp`, off by default): the toggle, and under it, in `warn`: `turning this on marks this device as online, which stops your phone from getting push notifications while joney runs`.

**Calls** (`bridge`, beta): enable the call endpoints, which changes nothing server-side and only unhides 10.19.

**Keys.** `j/k` move, `Enter` edit or toggle, `Esc` back, `Ctrl-S` save a text field, `r` reset to default.

**States.** Loading (`loading settings…`), unsaved changes (`unsaved · ctrl-s` in the status bar), save failed (`couldn't save: <bridge message>`), read-only field focused (`this is read-only through the bridge` in the status bar).

### 10.21 Labels

**Purpose.** WhatsApp labels, which the bridge supports fully (create, rename, recolour, delete, apply).

**Regions.** A full screen: the label list on the left, 24 columns, with colour swatch and chat count; the chats carrying the selected label on the right.

**States.** No labels (`no labels yet` / `n to create one`, and a note that WhatsApp may reject labels on non-business accounts), empty label (`no chats with this label`), create failed (`whatsapp rejected the label`), rename failed, delete confirm (`deleting a label doesn't delete the chats`).

**Keys.** `n` new, `r` rename, `c` colour (palette of 20), `Delete` delete, `Enter` open the label as a filtered chat list, `j/k`, `Esc`.

**Data.** `GET /labels`, `POST /labels`, `PATCH /labels/{id}`, `DELETE /labels/{id}`, `POST /chat/{jid}/label`.

### 10.22 Starred and archived

**Starred.** A view, not a screen: `Ctrl-K` then `starred`, or the `+` chip in the chat list. It lists messages starred on this device, newest first, grouped by chat, each row opening its chat at that message. Empty state: `nothing starred on this device`. The subtitle says `local to joney, whatsapp's starred list isn't in the bridge`.

**Archived.** A filter in the chat list (`+` chip, or `a` to archive the selected chat). Archived chats are hidden from All, shown under Archived, and unarchiving returns them. The bridge supports `GET /chats?archived=true`, so this one is real and shared with the phone.

### 10.23 Diagnostics

`Ctrl-L`. One screen, read-only, for when something is wrong. Sections: bridge (address, version from `/app/info`, reachable or not, latency of the last 10 requests), socket (connected, last frame time, frames per minute, reconnects since start), account (slot id, state, JID, business or not), store (messages cached, chats cached, disk used), UI (frame time p50/p99, memory resident, decoded images held, entries in the LRU), queue (unsent, pending media, in-flight requests). `Ctrl-R` reconnects the socket, `Ctrl-Shift-R` restarts the daemon, `y` copies the whole thing as text for a bug report.

Data: `GET /app/info`, `GET /app/metrics` (process memory, CPU, storage sizes), the UI's own counters.

### 10.24 Keyboard help

`?`. An overlay listing every binding for the current context, generated from the same table the dispatcher uses, so it cannot go stale. Two columns, grouped by context, with the current pane's group first. `Esc` closes.

---
## 11. Build order

Four tiers. Tier 0 is the shortest path to a client that can be used for real messages, not a demo. Do not start a tier before the one below it is finished and render-verified, because every later screen borrows the frame, the state vocabulary and the keymap from it.

### Tier 0: a client he can actually use

1. Frame and panes (section 5), palette (4.2), glyphs (4.3), status bar and banner (6).
2. Connect and pair: 10.1, 10.2 with QR and pairing code.
3. Chat list: 10.4 with All only, times, previews fetched per visible row, sorting.
4. Conversation: 10.5 with text messages, date dividers, grouping, own-message ticks, scroll and `PageUp` older.
5. Composer: 10.7 with plain text, `Enter` send, `Ctrl-J` newline, optimistic send and reconcile.
6. Live updates: the daemon's event stream wired to `MessageNew`, `Receipt`, `AccountState`, plus the offline and reconnecting banner.
7. Media, read-only: images as half-block tiles, documents as metadata rows, download on `Enter`.

Done when: pair a real account, read a real conversation, send a real message, watch a reply arrive without touching anything, and the memory and frame-time budgets in section 9 hold at 140x40.

### Tier 1: it stops feeling like a viewer

1. Unread: the built-in Unread list, the local count, badges, mark read and unread on open and on `u`.
2. Archive, pin, mute, with the local-state caveats from 3.2 visible in the UI.
3. Message actions: reply, react, edit, revoke, delete, copy, star (10.12).
4. Attachments out: image, document, video, with captions (10.9).
5. Search: in-conversation (10.6 first half) and jump to date.
6. Message info, and the toast and confirm systems completed.
7. Contact info (10.14) read-only.

Done when: a whole day of real use needs no other client for text, images and documents.

### Tier 2: the rest of the composer and the social surfaces

1. Emoji picker, sticker picker, GIF library (10.8).
2. Voice notes: record, send as `ptt`, play, played receipt (10.10).
3. Polls: create, vote, results (10.13).
4. Forwarding, multi-select, labels (10.21).
5. Group info and management (10.15), communities read-only (10.16).
6. Channels: list, thread, info, directory (10.17).
7. Settings: profile, privacy (read-only), notifications, appearance, storage, accounts (10.20).
8. Global search (10.6 second half).
9. Starred view (10.22).

Done when: nothing in the tier-2 list is missing from a week of real use.

### Tier 3: the long tail

1. Status posting and deleting (10.18).
2. Calls, beta and off by default (10.19).
3. Diagnostics (10.23), keyboard help generated from the dispatcher (10.24).
4. Multi-account switching (10.3).
5. Scheduled sends and blasts, which the bridge already supports, if they turn out to be wanted.
6. Accessibility pass: an ascii glyph set, a light palette, and a check that every colour pair meets contrast at 4.5:1.

### How each screen is verified

Every screen, state and overlay is **guilty until proven innocent**. A screen counts as done only when it has been rendered and looked at, at 140x40, 100x30 and 180x50, in each of its states, including the ones that are hard to trigger (offline, empty, no results, error). A state that has never been drawn is not implemented, and a commit that adds one says which states were rendered.

---

## 12. Appendix

### 12.1 Bridge field to entity field

| Entity field | Source |
|---|---|
| `Chat.jid`, `name`, `last_message_at`, `archived`, `ephemeral_secs`, `labels` | `GET /chats` |
| `Chat.preview`, `preview_kind` | `GET /chat/{jid}/messages?limit=1`, first row's `content` and `media_type` |
| `Chat.unread` | `GET /labels` (type `UNREAD`) then `GET /chats?label_id=` |
| `Chat.unread_count` | daemon watermark; no bridge field |
| `Chat.pinned`, `muted_until`, `draft`, `last_read_at` | daemon-local |
| `Message.id`, `chat_jid`, `sender_jid`, `sender_name`, `text`, `ts`, `from_me`, `media_type`, `reactions`, `filename`, `file_length` | `GET /chat/{jid}/messages` |
| `Message.reply_to`, `reply_preview` | `context_metadata.replied_to_id` plus a local lookup; live events carry `replied_to_id` and `quoted_body` |
| `Message.ack` | `message.ack` events (`receipt_type`: delivered, read, played) |
| `Message.edited_at` | `message.edited` events |
| `Message.forwarded` | `forwarding_score` on events; not stored per message |
| `Message.view_once` | `view_once` on events |
| `Message.expires_at` | `expiration` on events, `ephemeral_expiration` on the chat |
| `Message.poll` | `poll` object on events |
| `Message.location` | `location` / `live_location` on events |
| `Message.contacts` | `contact` / `contacts_array` on events |
| `Media.*` | `media_info` on events (`mime_type`, `file_length`, `width`, `height`, `seconds`, `ptt`, `gif_playback`); `GET /message/{id}/download` for the bytes |
| `Presence` | `presence` events, after `POST /user/presence/subscribe` |
| `ChatPresence` | `chat_presence` events (`typing`, `recording`, `paused`) |
| `GroupParticipantsChanged` | `group.participants` events |
| `GroupInfoChanged` | `group.info` events |
| `LabelChanged` | `label.edit`, `label.association` |
| `NewsletterUpdate` | `newsletter.message` events |
| `AccountState` | `device.connected`, `device.disconnected`, `device.logged_out`, `device.temporary_ban`, `device.reachout_timelock`, plus `GET /devices/{id}/status` |

### 12.2 Open questions for whoever builds the daemon

These do not block the UI, but the UI assumes an answer:

1. Does `GET /chats?label_id=<built-in UNREAD list id>` filter correctly, or does it reject a built-in list id? If it rejects, the daemon derives unread from its own store and the badge is count-only.
2. Does the bridge's local store keep enough per-chat state for the daemon to know pinned and muted without asking the phone? If it does, the daemon should adopt it and the "local" caveats in 3.2 shrink to nothing.
3. On reconnect, how much does the daemon refetch: the whole chat list, or a delta? The UI assumes the whole list plus the open chat's last page.
4. Are `message.ack` events reliable enough on a flaky connection to drive ticks, or should the daemon also poll `GET /chat/{jid}/messages` for own-message state after a reconnect?

### 12.3 Deliberately out of scope for v1

- Video playback inside the terminal.
- Map tiles for locations.
- WhatsApp's own GIF search (not in the bridge).
- Viewing other people's statuses (not in the bridge).
- Group voice and video calls (not in the bridge).
- Message translation, AI features, or anything that reads messages with a model.
- Themes beyond one dark palette and one light palette.
- Mouse support beyond scroll wheel, if that turns out to be free.

### 12.4 One page summary, for the impatient

Four panes: rail, list, thread, info, with a status bar and a banner. One accent, no gradients, no emoji in chrome, 12-hour clock. One overlay at a time, one announcement per cause in the status bar, one banner for connection state, three toasts maximum. Keys are letters in lists and `Ctrl`-modified for anything global; `Esc` always goes back and `q` quits. Only what is on screen is rendered, decoded or fetched; media decodes at display size and is culled when it scrolls away; history loads only when asked for. Where the bridge cannot do something, the screen says so in one line instead of faking it.

