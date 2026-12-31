# Joney - terminal WhatsApp client: UI specification

> **This document describes the client on `integrate/themed-tui`.** Version 2.0,
> 31 December 2026, brought the spec in line with the branch: the themed two-pane
> client with a wallpaper, cards for every secondary surface, and a key model taken
> from the dispatcher rather than from the plan. The changelog below says what moved
> and what was dropped. The first UI this document described still lives on
> `work/agent-night` at d095884, and is history.


## Changelog for 2.1, 31 December 2026 (night)

Written against the same branch, the same evening. Nothing in 2.0 was reversed;
these are the places where the document was behind what the client now does, and
one class of fault it did not name.

- **Answers that were never read.** Four commands were sent and their answers
  dropped on the floor, because the reply match ends in `_ => {}`: the group's
  invite link (`i` asked, nothing drew it), the member export (`e` promised a CSV
  and wrote none), following or muting a channel (the card went on saying
  "mute"), and the phone's status audience (the composer could only say "the
  audience set on your phone"). All four now show what came back. The catch-all
  is what let them sit there, so §10.36 says how to sweep for the next one.
- **§10.6 search.** One card with two scopes: a chat's messages when a chat is
  open, every chat when none is. Flat rows that name their chat, and a note that
  says how many messages were looked at.
- **§10.7 composer.** The other side is told when a message is being written, and
  told again when the box empties. A group that limits posting to admins now
  refuses the box before the words are typed, not after the send fails.
- **§10.14 contact info.** The card asks for the business profile as it opens, so
  it may say "business account" and draw the about line.
- **§10.15 group info.** The invite link the card asks for is kept and drawn, and
  `I` asks for a new one, which kills the old.
- **§10.18 channels.** Following and muting are said out loud and the card is
  asked again, because it draws only what the server says.
- **§10.20 status.** The composer asks who sees a status and says it in the
  phone's own word.
- **New since 2.0:** the new-group card (§10.29), Enter on a channel card loading
  its posts, labels on a chat from its menu (§10.25), and joining a group from the
  link someone sent (main menu, "Join a group").

## Changelog for 2.0, 31 December 2026

**The branch is the product.** This document now describes the client that
exists: the themed two-pane client on `integrate/themed-tui`, with a wallpaper
behind it and every secondary surface drawn as a card. Version 1.1 described a
four-pane client that was designed before the theme work and never built. Where
the two disagreed, the branch won, because the branch compiles, has tests, and has
thirteen frames.

**What moved.**

- **§4.1–4.2, the inks.** One dark palette became a set of themes and a `Skin`
  derived from the chosen theme. The palette table is gone; `themes.rs` is the
  source of the values.
- **§5, the frame.** Four panes with a rail and an info pane became two panes, a
  wallpaper and a one-row footer. The width ladder is now one threshold: below 80
  columns there is one pane at a time.
- **§6, how state is announced.** The status bar's three slots became the footer's
  hint row, the connection dot and word, and a single toast pill.
- **§7, overlays.** Framed modals became cards: a box with the card's name on its
  top edge, centred over the panes.
- **§8, the keys.** Rewritten from the dispatcher in `app.rs`, not from the plan.

**Considered and dropped, with the reason.**

- **The rail** (5 columns, chats/channels/calls/settings). Dropped: the client has
  one list and one thread, and every other surface opens as a card or a popup from
  a key. A rail for four sections that are all one keystroke away was a column of
  chrome for nothing.
- **The info pane** (34 columns, right side). Dropped: the contact, group and
  channel cards do the same job as a centred card and can be any size they need,
  including 34 columns, without permanently spending a third of a narrow terminal.
- **The four-pane width ladder** (132 / 110–131 / 96–109 / 80–95 / 64–79). Dropped
  with the panes it described. What survives is the single threshold below.
- **One palette, no themes.** Dropped: the client ships eleven themes, a theme
  switch on `F2` and a theme list on `F3`, because the wallpaper is the thing he
  looks at all day and one palette cannot carry eleven wallpapers.
- **The status bar's three slots.** Dropped: the footer's left side is the hint
  row for the focused pane, its right side is the connection dot and the theme
  name, and anything that must be said is said in a toast.
- **No letter type-ahead in the chat list.** Dropped: typing in the list filters
  it. `q` quits only with `Ctrl`.
- **`Ctrl-J` as a newline in the composer.** Dropped: `Ctrl-J` is jump-to-date in
  an open chat, everywhere, and the composer's newline is `Enter` with `Alt`, which
  is what the composer's own hint row says.

**Fixed in this pass.** §10.6 contradicted itself about in-conversation search;
it now describes only what exists. The double binding of `Ctrl-J` is gone with §8.

Version 1.1, 24 December 2026. Version 1.1 moves the ceiling from what a REST wrapper exposed to what a linked device can do, and adds the screens that follow from that: group admin, polls, channels including creation, communities, profile and photo, writable privacy, status, and calls as a declared surface. Version 1.0 was written against a wrapper's endpoint list. Written for the person (or model) building the interface. It is a build document, not a proposal: where it says a key does something, that is the binding; where it says a region is 32 columns, that is the default.

Read sections 1 to 9 before writing any code. Sections 10 onward are the screens. Section 11 is the build order.

---

## 1. What Joney is, and the two halves

Joney is a WhatsApp client that runs in a terminal. Rust, ratatui for the UI, a Rust backend that owns everything of ours, and one small Go sidecar that holds the WhatsApp session.

There are three pieces:

1. **The sidecar.** Go, wrapping whatsmeow, holding the paired session. It speaks the WhatsApp protocol, keeps the noise and signal state, and emits session events. It is not a product and it has no UI; it exists so the session lives in one process that understands WhatsApp.
2. **The backend.** Joney's own Rust backend. It owns the store (messages, chats, media cache, local view state), the event fan-out, retries, media download and decode, the search index, and the command surface. It talks to the sidecar over a local socket.
3. **The UI.** This document. It renders state, takes keys, and sends commands to the backend. It owns no network code, no decoding beyond what section 9 describes, and no persistence beyond drafts and view state.

Two people can build the UI and the backend in parallel because section 2 fixes the interface between them. If the UI needs a field, it is in section 2. If it is not in section 2, the UI does not get it.

The important consequence of owning the sidecar: **the ceiling is what a linked WhatsApp device can do, not what a third-party REST wrapper chose to expose.** Section 3.3 lists the surfaces that are achievable and therefore must be built. Section 3.2 lists the few that are genuinely out of reach, with the reason, so nobody burns a week on them.

### The hard constraints, stated once

- **Low memory.** Idle under 45 MB resident for the UI process. A chat with 5,000 messages loaded under 120 MB. These are budgets, not aspirations: section 9 defines what breaks them.
- **Fast.** A keypress produces a frame in under 16 ms. Opening a chat from local store in under 150 ms, from the network in under 400 ms.
- **Lazy.** Only what is on screen is rendered, decoded, or fetched. Nothing is preloaded "just in case". History loads when the user scrolls to it.
- **Everything WhatsApp Web has**, except where a linked device physically cannot do it (section 3.2, and the gap line on each screen).

---

## 2. The backend interface

The UI talks to the Rust backend over a local socket (Unix domain socket; named pipe on Windows). Two channels: a request/response command channel, and a push event stream. Field names below are the contract.

### 2.1 Entities

```
Account
  device_id      string     sidecar session id
  jid            string     "9198...@s.whatsapp.net", empty until paired
  phone          string     digits, no plus
  display_name   string
  state          enum       disconnected | connecting | connected | logged_in
  is_business    bool
  restricted     string?    reason, when WhatsApp has limited the account

Chat
  jid              string    "…@s.whatsapp.net" | "…@g.us" | "…@newsletter" | "status@broadcast"
  kind             enum      dm | group | channel | status | broadcast
  name             string
  last_message_at  timestamp
  preview          string?   last message, one line, backend-truncated to 120 chars
  preview_kind     enum?     text | image | video | audio | voice | document | sticker | gif | location | contact | poll | system | call
  archived         bool
  ephemeral_secs   int       0 = off
  labels           string[]
  unread           bool      WhatsApp's own unread flag, from app state
  unread_count     int       backend-computed count
  pinned           bool      from app state
  muted_until      timestamp? null = not muted
  draft            string?   local-only
  last_read_at     timestamp? local-only watermark
  parent_jid       string?   community parent, for groups

Message
  id            string
  chat_jid      string
  sender_jid    string
  sender_name   string
  ts            timestamp
  from_me       bool
  kind          enum      text | image | video | gif | audio | voice | document | sticker |
                          location | live_location | contact | contacts | poll | system | call | revoked
  text          string?
  reply_to      string?
  reply_preview string?
  media         Media?
  reactions     Reaction[]
  edited_at     timestamp?
  starred       bool         local-only
  forwarded     int
  view_once     bool
  expires_at    timestamp?
  ack           enum         pending | sent | delivered | read | played
  poll          Poll?
  location      Location?
  contacts      ContactCard[]?

Media
  kind, mime, filename?, bytes, width?, height?, seconds?
  state         enum      remote | downloading | ready | failed | expired
  local_path    string?   only when state = ready
  thumb         bytes?    ≤ 32x32 RGB, only if already present

Reaction          emoji, sender_jid, sender_name, ts
Poll              question, options: PollOption[], max_answers, my_votes: string[]
PollOption        name, votes, voters: string[]?   (voters only on demand)

GroupDetail
  jid, name, topic, topic_set_at?, owner_jid, created_at
  participant_count, admin_count
  is_locked, is_announce, is_ephemeral, disappearing_secs
  is_join_approval_required, member_add_mode, addressing_mode
  is_parent, linked_parent_jid?, is_default_sub_group
  invite_link?          only when the account may read it
  pending_requests      int
GroupMember       jid, phone?, lid?, display_name?, is_admin, is_super_admin

ChannelInfo
  id, name, description, subscriber_count, verification?, invite_code?
  muted                bool
  following            bool
  owned                bool     created by this account
  picture_url?         channel art, when WhatsApp returns one

CommunityInfo
  jid, name, description?, announcement_jid?, groups: {jid, name, member_count}[]

StatusPost
  id, kind: text|image|video, text?, media?, background?, font?
  posted_at, expires_at
PrivacySettings
  last_seen, profile_photo, about, status, read_receipts, group_add
  each: enum  everyone | contacts | contacts_except | nobody | undefined
Profile
  push_name, about, jid, phone, picture_id?, picture_url?

Event (push)
  MessageNew{message}            MessageEdit{id, chat_jid, text, edited_at}
  MessageRevoked{id, chat_jid}   MessageDeleted{id, chat_jid}
  ReactionChanged{message_id, chat_jid, reactions[]}
  Receipt{message_ids[], chat_jid, kind: delivered|read|played, from_jid}
  ChatUpsert{chat}               ChatRemoved{jid}
  ChatFlagChanged{jid, archived?, pinned?, muted_until?, unread?, unread_count?}
  Presence{jid, state: available|unavailable, last_seen?}
  ChatPresence{jid, state: typing|recording|paused}
  GroupParticipantsChanged{group_jid, added[], removed[], promoted[], demoted[]}
  GroupInfoChanged{group_jid, fields[]}   GroupRequestsChanged{group_jid, pending}
  LabelChanged{labels[]}                  ProfileChanged{profile}
  PrivacyChanged{settings}                StatusChanged{posts[]}
  ChannelChanged{id, muted?, following?, subscriber_count?}
  ChannelUpdate{jid, reactions?, views?, forwards?}
  CallState{call_id, state, from_jid?, duration?}
  AccountState{account}
  SendQueued{client_id, chat_jid}         SendResult{client_id, ok, message_id?, error?}
  MediaProgress{message_id, chat_jid, percent}   MediaReady{message_id, chat_jid, media}
  Backlog{chat_jid, count}
```

### 2.2 Commands

Every command is a request with an id and returns ok or an error with a code and a human string. Commands that change something the user can see are **optimistic**: the UI applies the change immediately, the backend confirms or reverses it, and `client_id` ties the two together.

```
send_text{chat_jid, text, reply_to?, mentions[], client_id}
send_media{chat_jid, path, kind, caption?, reply_to?, voice_note?, view_once?, client_id}
send_poll{chat_jid, question, options[], max_answers, client_id}
send_status{kind, text?, path?, background?, font?, client_id}
delete_status{post_id}
react{chat_jid, message_id, emoji}      unreact{chat_jid, message_id}
edit{chat_jid, message_id, text}        revoke{chat_jid, message_id}
delete_local{chat_jid, message_id}      forward{chat_jid, message_id, to_jid[]}
star{chat_jid, message_id, on}
mark_read{chat_jid, up_to_message_id?}  mark_unread{chat_jid}
mark_played{chat_jid, message_id}       typing{chat_jid, state: start|stop}
pin{chat_jid, on}        mute{chat_jid, until?}        archive{chat_jid, on}
disappearing{chat_jid, secs}
label_add{chat_jid, label_id}   label_remove{chat_jid, label_id}
label_create{name, color}  label_rename{id, name, color}  label_delete{id}
poll_vote{chat_jid, message_id, options[]}
load_older{chat_jid, count}      load_messages{chat_jid, before?, limit}
download_media{chat_jid, message_id, want: thumb|full}
presence_subscribe{jid}
contact_list{}  contact_info{jid}  avatar{jid}
group_info{jid}  group_participants{jid}  group_requests{jid}
group_add{jid, participants[], send_invite?}   group_remove{jid, participants[]}
group_promote{jid, participants[]}             group_demote{jid, participants[]}
group_request{jid, participant, approve}
group_set{jid, field, value}   field: name|topic|photo|locked|announce|member_add_mode|join_approval|disappearing
group_invite{jid}  group_revoke_invite{jid}  group_join{link}  group_leave{jid}
community_info{jid}
channel_info{id}  channel_create{name, description?}  channel_update{id, name?, description?}
channel_follow{id, on}  channel_mute{id, on}
channel_messages{id, before?, count?}   channel_directory{view?, query?, cursor?}
profile_get{}  profile_set{field, value}   field: pushname|about|photo
privacy_get{}  privacy_set{field, value}
call_start{jid}  call_answer{call_id}  call_reject{call_id}  call_hangup{call_id}  call_state{}
account_login_qr{device_id}  account_login_code{device_id, phone}
account_logout{device_id}  account_reconnect{device_id}  account_list{}
```

### 2.3 Rules the backend owes the UI

- **One event stream, deduplicated.** WhatsApp can deliver the same event twice. The backend drops duplicates by `(event, id, timestamp)`.
- **Never block the UI.** Every command returns within 50 ms with "accepted" or an error. Slow work reports through events.
- **Local store first.** `load_messages` serves from disk instantly and reports `Backlog` when it has fetched more. The UI never waits on the network to draw a chat it has seen before.
- **Own sends are not echoed.** A sent message is inserted locally at once and reconciled on `SendResult`.
- **App state is real.** Pinned, muted, archived and unread come from the session's app-state sync, so they match the phone. If the sidecar cannot surface a given flag yet, the field falls back to local state and the UI labels it (3.4).
- **Text is pre-truncated for single-line uses** (`preview`, `reply_preview`). The UI does not measure and slice strings for the list.

---
## 3. What is achievable, what is not, and what is ours

Because Joney owns the sidecar, the limit is the protocol, not somebody's endpoint list. This section is the line between "build it" and "don't". Screens later in the document cite it.

### 3.1 The real-time channel

The sidecar emits session events; the backend normalises them into the `Event` union in 2.1 and fans them out to the UI. Nothing is polled except the connection state.

Two rules the UI must respect:

- **Events are not replayed.** A socket that drops loses whatever happened while it was down, and WhatsApp itself does not resend history. On reconnect the backend refetches the chat list and the open chat's last page, and the UI re-renders from that. The banner says `reconnecting`, and when it clears, the content may have changed underneath: do not preserve scroll position across a reconnect for the open chat, jump to the newest message instead.
- **A socket that falls behind is dropped, not throttled.** Treat it as a reconnect, not an error.

### 3.2 Genuinely unavailable, and why

Short list. Everything not on it is buildable and belongs in 3.3.

| Surface | Why it cannot work | What Joney does |
|---|---|---|
| **Viewing other people's statuses** | WhatsApp delivers contacts' status updates to the primary phone; a linked device is not handed the status list, and there is no query for it. Posting and deleting your own status do work. | The Status screen posts, lists your own posts and deletes them. One `dim` line says viewing others' statuses is not possible from a linked device. No fake viewer, no empty ring row. |
| **Reacting to channel posts** | Channel messages live outside normal chat storage, and the reaction path is keyed by a chat message id. Reaction **counts** on channel posts are readable and are shown. Sending a reaction is not. | Channel posts show their reaction counts. `e` on a channel post says `reactions on channels can't be sent from a linked device` in a toast and does nothing else. |
| **Creating or administering a community** | No community creation, no community member list, no community-level admin actions are exposed to a linked device. | Communities are read-only: parent, announcement group, sub-groups, each openable as a chat. The screen says `read-only` in its header rather than offering greyed buttons. |
| **WhatsApp's own linked-devices list** | The list of devices linked to the phone is a phone-side view; there is no query for it. | Settings shows Joney's own accounts instead, titled "Accounts", with a line saying they are not the phone's linked devices. |
| **Edit history beyond what we saw** | WhatsApp sends the new text only, never the previous versions. | Message info shows edits Joney observed while running. Earlier ones are simply absent, with no placeholder. |
| **Who viewed your status, view counts** | Not delivered to linked devices. | Nothing. Own posts show no view count at all rather than `0 views`. |
| **Renaming a channel** | whatsmeow has no route to change a channel's name or description from a linked device, and the daemon refuses `channel_update` with that reason. | Creating a channel is offered on the channels list where a sidecar can make one. Nothing offers a rename, because a key that cannot do its job is not advertised. |
| **Group voice and video calls, community calls** | Only 1:1 calls have a protocol path worth having. | Calls are declared and visibly unsupported (10.21). |

### 3.3 Available, and therefore required

Every one of these is achievable and is expected to be built. A screen that omits one of them is incomplete, not scoped.

| Surface | Notes for the backend |
|---|---|
| **Group admin, in full** | Create, add (with `send_invite` fallback), remove, promote, demote, join requests approve and reject, invite link get and revoke, name, topic, photo set, locked, announce, member add mode, join approval, disappearing timer, leave, export participants. |
| **Channels** | Directory with views and categories and cursor paging, follow, unfollow, mute, unmute, read posts, media download, counters (views, forwards, reactions). **Create a channel** where a sidecar can make one; renaming one or changing its description is not available from a linked device (3.2). |
| **Polls** | Create with question, options and max answers; vote and withdraw; results with counts. |
| **Profile** | Push name, about, profile photo upload and removal. |
| **Privacy** | Read **and write** last seen, profile photo, about, status, read receipts, group add. |
| **Presence and typing** | Subscribe per contact; receive and send typing. The notification caveat in 10.24 still applies and is still shown. |
| **Calls** | 1:1 voice, beta: start, answer, reject, hang up, state, call log. Specced as declared-unsupported in 10.21, so the surface exists before the feature does. |
| **Labels** | Create, rename, recolour, delete, apply and remove on chats. |
| **Blocklist** | List, block, unblock. |
| **Chat state** | Pin, mute, archive, mark read and unread, disappearing timer, all through app-state sync so they match the phone. |
| **Message actions** | React, edit within the window, revoke, delete for me, forward, star, mark played, download media, view-once. |
| **Contacts and avatars** | Contact list, per-contact profile info, avatars for people, groups and channels. |
| **Search** | A **local index over the stored history**, not a fan-out of requests. See 10.6. |
| **Status** | Post text and media with background and font, delete a post. |

### 3.4 What stays local by design

These are not gaps and they are not "not built yet". They are Joney's own state, and the UI says so where a user could otherwise be confused:

- **Drafts**, per chat.
- **View state**: pane widths, active filter, last opened chat, scroll position.
- **Starred on this device**, if the session does not expose a readable star flag. The starred view is then titled that way.
- **Media cache and the decoded-image LRU** (section 9).
- **Notification settings and chat appearance.** WhatsApp has no notion of these for a linked client.
- **Presence opt-in.** Off by default, with its consequence printed next to the toggle.

---
## 4. The terminal as a design surface

### 4.1 What the screen is made of

Everything is drawn on a character grid, and the grid is laid over a wallpaper.
There are no images in the ordinary sense, no rounded cards, no drop shadows. The
design comes from alignment, spacing, the weight of colour, one accent per theme,
and the ground everything sits on.

Rules:

- **One accent, per theme.** It marks the focused thing, the unread thing, the
  active filter and the key names in the hint row. A theme has exactly one accent
  hue and nothing else competes with it.
- **The wallpaper is the one picture.** `ui::behind` draws the theme's scenery
  behind every pane; the panes themselves are glass over it (`Pen::glass`, 0.84
  opacity). The scenery is the only place where more than one hue is used for
  decoration, and it never carries information.
- **Chrome is single-width glyphs.** Emoji are double-width and break alignment.
  They appear only inside message bodies, reactions and the emoji picker, where
  width is computed with a real East Asian width table.
- **Panes have no frames.** The list and the thread are separated by the wallpaper
  showing through a one-column gutter, not by box drawing. A frame means one thing:
  a card, which is modal.
- **Alignment is the design.** Names left, times right, badges right of the time,
  the same column plan on every row so the eye can run down it.

### 4.2 The inks

There is no fixed palette. A theme is a handful of base colours — `paper`, `ink`,
`accent`, `mine`, four wallpaper `paints`, a `wall` and a `light` flag — and `Skin`
derives the seventeen inks a frame needs from them, in `crates/joney-tui/src/themes.rs`.
Two of the derivations matter when you draw something new:

- On a light theme a white bubble is no bubble, so `theirs` is a shade darker than
  `paper`; on a dark one it is a shade lighter.
- `hover` and `select` are blends of the side ground with the ink and the accent,
  so they follow the theme rather than being picked.

The inks a card or a pane may use, and what each is for:

| Ink | Used for |
|---|---|
| `paper` | the theme's base ground |
| `side` | behind the chat list and the bars |
| `panel` | cards, chips and fields |
| `hover` | the row under the pointer |
| `select` | the chosen row, the active filter |
| `line` | card borders, dividers, rules |
| `text` | primary text |
| `dim` | timestamps, secondary text, metadata |
| `faint` | placeholders, disabled, key lines on a card |
| `accent` | focus, unread, the active filter, your own name |
| `on_accent` | ink on an accent ground |
| `theirs` | the ground behind someone else's message |
| `mine` | the ground behind yours |
| `read` | a tick that has been read |
| `good` | connected, sent, someone typing |
| `warn` | reconnecting, pacing |
| `bad` | errors, destructive, offline |

The eleven themes are `koi`, `ember`, `doodle`, `tide`, `rain`, `aurora`, `lagoon`,
`kintsugi`, `indigo`, `firefly` and `mango`. `F2` switches to the next one, `F3`
opens the list, and the footer names the one in use.

**A card never reaches for a colour of its own.** Every card takes a `&Skin` and
draws from the table above; `tests/skin.rs` draws each card with the app's own skin
and fails on any cell whose ink or ground is not one of those seventeen. A label's
own colour is the account's data, not the skin's, and is the one allowed exception.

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
⚑ pin, in the chat info card only, never on a list row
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

- Chat row: `9:41 pm` for today, `Yesterday`, the weekday (`Mon`) from two to six days back, `22/12` within this year, `22/12/25` beyond it. A stamp ahead of the clock - a wrong clock on the other end - shows its clock rather than a day this week.
- The row's ladder is computed from the frame's clock, not the machine's, so the same frame drawn for a fixed moment says the same thing anywhere.
- Thread date divider: `Today`, `Yesterday`, the weekday alone (`Monday`) from two to six days back, then `22/12/2025`. Left-aligned two spaces in, `dim`, one row, above the first message of each day. The first message of the loaded window always carries one, because the message before it is not loaded.
- Message info: the full `Thu 24 Dec 2026, 11:44 am`.
- Relative times only where a duration is the point: "expires in 6 days", "muted for 8 hours".

### 4.6 Width and Unicode

- All layout arithmetic in display columns, not bytes or chars. Use a Unicode width table for message text, names, and emoji.
- Combining marks and ZWJ sequences are one cell where the table says so. If a name is wider than its column, truncate with `…` at a grapheme boundary.
- Right-to-left text renders in logical order with no bidi reshaping in v1; note it as a known limitation rather than half-doing it.

---

## 5. The frame: two panes, one footer

```
┌───────────────────────┬──────────────────────────────────────────────┐
│ list                  │ thread                                       │
│ 32% of the width,     │ everything that is left                      │
│ 30 to 44 columns      │ header · messages · composer                 │
└───────────────────────┴──────────────────────────────────────────────┘
 Enter send   ↑ choose a message   Esc chats   F1 help      F2 koi  ● connected
```

- **List.** `body.width * 32 / 100`, clamped to 30–44 columns. It holds the chats
  and the filter chips, and typing in it searches it.
- **Thread.** Everything that is left. With no chat open it is the welcome pane:
  `Hello!`, and the line that tells you to pick a chat or start typing a name.
- **Conversation.** Three parts: a header (3 rows when the window is 28 rows or
  taller, otherwise 2), the messages, and the composer.
- **Header.** The chat's avatar, its name in `text` bold, and under it one line of
  what the other side is up to — `typing…` in `good`, `recording a voice message…`,
  `N people` for a group, `last seen …`, `online` — then `Search` and `Menu`
  buttons on the right. When the thread has the whole window there is also a `‹`
  pill on the left that goes back to the list.
- **Footer.** Always the bottom row. Left: the hint row for whatever has focus —
  the key in `accent`, what it does in `dim`. Right: `F2` and the theme's name, then
  a `●` in `good`, `warn` or `bad` with the connection word (`connected`, `offline`,
  `connecting…`, `not linked`). Hints are dropped from the right when they would be
  cut in half: a hint cut in half is worse than none.
- **Wallpaper.** `ui::behind` draws the theme's scenery over the whole window, and
  the panes sit on it as glass at 0.84 opacity.
- **Cards.** Every other surface is a card centred over the panes (§7).

**Width.** There is one threshold: below 80 columns only one pane is shown. It is
the list, unless a chat is open and the list does not have focus, in which case it
is the thread. Below 24 columns or 8 rows the client draws one line,
`Make me a little bigger`, and nothing else.

**Focus.** Three states: the list, the thread, the composer. `Tab` cycles them.
The composer holds a real terminal cursor; the other two show what is chosen with
`select` and `accent`.

**Resizing.** There is none. The list is a share of the width, not a pane you drag,
and the only thing that changes it is the window itself.

## 6. How state is announced

The principle survives the change of frame: **a pane does not invent a place to
say something.** The list and the thread never draw a loading line, a spinner or an
error of their own; the places that say things are the footer, the toast, and — for
a card — the card itself.

| State | Where it appears | What it says |
|---|---|---|
| Connection | the footer, right, always | `● connected` in `good`, `● connecting…` in `warn`, `● offline` in `bad`, `● not linked` in `bad` |
| What the keys do here | the footer, left | the hint row for the focused pane, key in `accent`, action in `dim` |
| Something just happened | a toast pill, top right of the body | one line: a copy confirmation, a mute, a send that failed |
| A card is asking | inside the card | `asking the store…`, `daemon asking…`, `asking the server…` — a card is allowed to say what it is waiting for, because it is modal and the wait belongs to it |
| A request failed | toast, and the card keeps what it had | the card never blanks on error |
| A pane is loading its first page | nowhere | the pane is empty until there is something true to put in it |

Rules:

1. **One announcement per cause.** Three failed loads say it once.
2. **Announcements clear themselves.** A toast lives a few seconds and then the
   spring takes it away; the footer's connection word is state, not news, and stays
   until it is no longer true.
3. **Errors keep the data.** A failed refresh never empties a pane or a card that
   had content.
4. **Cards may say what they are waiting for.** That is the one exception to "a
   widget never renders its own loading state", and it is the right exception: a
   card covers the frame, so there is nowhere else to put the sentence.

## 7. Cards, popups, confirmations, toasts

Every surface that is not the list, the thread or the footer is a **card**.

**The card.** A box in `line` with the card's name on its top edge, over the
`panel` ground, centred in the window, drawn by `ui::card(buf, area, title, skin)`.
Its size is its own: 34 columns for contact info, 52 for settings and for the poll
picker, 40 for jump to a date, wider for a list of hits. A card that needs more
rows takes them; the frame it was shot in is in §9.

**Rules.**

- One card at a time. Opening another replaces it.
- A **popup** (a menu, a prompt, a confirmation, the forward picker) draws above
  the card that opened it and takes the keys first, so a prompt opened from a card
  types into the prompt and not into the card underneath. The four global keys —
  `Ctrl-Q`, `F1`, `F2`, `F3` — still win over both.
- `Esc` closes the topmost thing. A card that is the only thing open closes on
  `Esc`; a card with a popup over it closes the popup first.
- A card takes the keys while it is open: arrows move, `Enter` does, `Esc` leaves,
  and the letters it advertises in its own key line do what the line says. A key
  that cannot do its job is not advertised — the footers were audited for exactly
  this and six of them were lying.
- No card needs a mouse, though buttons are clickable where they are drawn.

**Confirmations.** Anything destructive or sent on someone else's behalf asks
first, in a popup that names the object and the consequence in the user's terms.
Confirmations are required for: revoke, delete for me, delete chat, leave group,
remove member, demote an admin, block, clear history, log out an account, unlink a
device.

**Toasts.** One at a time, one line, a pill at the top right of the body, `accent`
ground or `bad` for a failure, sprung in and out. They carry: send failures, media
failures, copy confirmations, "muted", "pinned". They never carry anything the
footer already says.

## 8. Keys

**Priority, first match wins:**

1. **A popup**, if one is open. It takes everything except `Ctrl-Q`, `F1`, `F2`
   and `F3`.
2. **A card**, if one is open. It takes the keys it advertises and closes on `Esc`.
3. **The focused pane**: the list, the thread, or the composer.

There is no fourth level: the client has no global binding that fires while a card
or a popup is up, because a card that is open owns the frame.

**Global, always available:** `Ctrl-Q` quit · `F1` help (the keys for what is on
screen, written by hand and checked against the dispatcher; it is not generated
from it, which is how two rows came to say things the code does not do) · `F2`
next theme · `F3` theme list · `Ctrl-X` blocked numbers ·
`Ctrl-K` focus the chat list · `Ctrl-N` new chat by number · `Ctrl-F` search: the
find line in an open chat, the card that searches every chat when none is open ·
`Ctrl-Shift-F` that same card from anywhere, inside a chat included · `Ctrl-J`
jump to a date, in an open chat · `Ctrl-P` compose a poll · `Ctrl-E` emoji ·
`Ctrl-O` attach ·
`Alt-Up` / `Alt-Down` previous / next chat · `Tab` / `Shift-Tab` next / previous of
the three focus states.

**The list:** `↑` / `↓` move · `Enter` open the chat and focus the thread · typing
filters the list · `Esc` clears the query, then clears the filter, then does
nothing · `→` goes to the composer of the open chat.

**The thread:** `↑` / `↓` move the message cursor · `PageUp` / `PageDown` scroll a
screen · `Enter` opens the message's menu — reply, react, forward, star, edit within
the fifteen minutes, copy, message info, media, delete · `g` goes to the message a
message answers · `Esc` back to the composer.

The thread deliberately has **a menu rather than a key per action**. Every action
the client can take on a message is in one list, drawn from the same `Act` values
that a click would fire, so the menu cannot drift from the bindings and there is no
letter to remember.

**The composer:** `Enter` sends · `Shift-Enter` or `Alt-Enter` starts a new line,
so a message can be more than one line · `Esc` leaves the composer and keeps the
draft · `↑` chooses a message to edit or answer · typing inserts.

**Cards:** each card's own last lines say what its keys are, and they are the
authority — `↑↓ choose · enter opens · esc closes` is the shape of all of them.
The letters a card advertises are the letters it handles.

**Forbidden:** do not bind a key that the footer or a card does not advertise; do
not add a vim command line; nothing may require a mouse. A key that cannot do its
job is removed rather than drawn greyed out.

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
- Thumbnails: only when the backend already has one. Never fetch a thumbnail to draw a list row.
- Video: never decoded. Show a poster frame if one exists, else a placeholder tile with duration and a `▶`. `o` opens the OS player.
- Stickers: first frame only. Animated stickers animate only while the cursor is on them, at 8 fps, one at a time.
- Voice and audio: playback is the backend's job, not the UI's. The UI draws the waveform from the cached amplitude array (32 bars, computed once by the backend) and a progress line.

**History.** Nothing is loaded until it is asked for.

- Opening a chat loads the newest 50 messages. `PageUp` at the top requests 50 more. There is no "load all", no prefetch of the next page, and no background sync of chats the user has not opened.
- Jump to date loads one page around the target and reports `loaded 50 messages around 12 Dec` in a toast.
- The backend may hold more in its store than the UI has; the UI asks for a window and holds a window (cap: 5,000 messages, oldest dropped first).

**Chat list previews.** Fetched per visible row only, one request each, cached permanently, at most 4 in flight. A row that has never been visible has no preview and shows only its time. This is deliberate: it is 30 requests on a screen, not 300.

**Avatars.** Fetched per visible row only, cached on disk as a 32x32 RGB blob (3 KB), never as a full image. Group and channel art follows the same rule, and falls back to initials when it is missing or refused.

**Avatars, as built.** `avatar.rs` reads the picture the daemon writes (the `image` crate the UI already links: PNG, JPEG and WebP), reduces it once to the 32x32 blob, keeps that blob in the user's cache directory - `$XDG_CACHE_HOME/joney/avatars`, or `~/.cache/joney/avatars` - one 3 KB file per chat, and draws it as 8 by 4 cells of half blocks, the same half block the rest of the client draws pictures with. When there is no picture, or it cannot be read, the tile shows the initials: the first letter of the first two words of the name. The contact card (10.14) asks as it opens, keeps one request in flight at a time because the answer does not name the chat, and reads the cache before asking at all. Not built: the avatar column in the chat list, and the same tile on group and channel cards.

**Events.** Applied to the in-memory store and the line index incrementally. A new message at the bottom does not reindex the chat; a deletion marks the line range dirty and reindexes from that point.

**Timers.** One timer at 12 fps, running only while something is in flight (a spinner, a progress bar, an animation). No timer when idle. No per-widget timers.

---
## 10. The screens

Each screen below gives its purpose, its regions with sizes, every state it can be in, the keys inside it, and the data it needs. Keys listed here are in addition to the global table in 8.2. Where a screen cannot do something, the reason is one of the rows in 3.2, and the screen says so in one line rather than faking it.

### 10.1 Boot and connect

**Purpose.** Get from "process started" to "logged in and reading". Most of the time this screen is invisible because the backend is already connected.

**Regions.** Full frame, centred block 40 columns wide, 6 rows:

```
        JONEY
        connecting…
        ● backend ok · ● session ok · ○ account
        Ctrl-L diagnostics · Ctrl-Q quit
```

**States.**

| State | Shows |
|---|---|
| Starting backend | `starting joney…` and the version |
| Bridge unreachable | `can't reach the joney backend`, the exact address, and `Ctrl-R retry` |
| Bridge ok, no account | Moves straight to 10.2 |
| Bridge ok, account logged out | `account logged out · Ctrl-L to pair again`, cached data readable behind it |
| Bridge ok, account connected | Skips this screen entirely, opens the chat list |
| Bridge ok, account restricted | `this account is restricted by WhatsApp · sending disabled until <time>` from the account's restricted state |
| Bridge ok, account banned | `this account was banned by WhatsApp` from the account's restricted state, with the reason and nothing else actionable |

**Keys.** `Ctrl-R` retry, `Ctrl-,` settings, `Ctrl-L` diagnostics, `Ctrl-Q` quit.

**Data.** `app_info` (version, media size limits, feature flags), `account_list`, `account_list` (`is_connected`, `is_logged_in`, `jid`, `is_business`).

**Gaps.** None. This screen is the honest face of everything the session cannot tell us.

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

The QR is drawn with half blocks from the backend's QR image, decoded once at 33x33 modules and rendered at 2 cells per module, so it is scannable. It is re-fetched when `qr_duration` expires (default 30 s) and the countdown is shown.

**States.**

| State | Shows |
|---|---|
| Loading QR | `getting a code…` |
| QR ready | The code and a countdown |
| QR expired | The code is replaced in place; a one-line note `code refreshed` in a toast, no toast |
| Waiting for scan | `waiting for scan…` and the countdown |
| Pairing code ready | `ABCD-1234`, the phone number it is for, and `enter this on your phone` |
| Pairing accepted | `paired as +91 …` and a 1 s hold before moving on |
| Rejected / expired code | `that code expired · p for a new one` |
| No QR image | `the backend didn't return a QR image` plus the path it tried, and `p` for code pairing |

**Keys.** `p` pair with a phone number (prompt, digits with country code), `r` refresh, `Esc` cancel and return to the account list, `Ctrl-Q` quit.

**Data.** `account_login_qr` (image, lifetime), `account_login_code` (the code to type), `AccountState` event, `account_list`.

**Gaps.** Passkey pairing needs a WebAuthn assertion the terminal cannot produce. The screen says `passkey pairing needs a browser` and offers QR instead.

### 10.3 Accounts

**Purpose.** Joney can hold several WhatsApp accounts because the backend can hold several sessions. This is where you switch or add.

**Regions.** A list in the middle 60 columns: one row per account, 2 lines each. Line 1: display name and phone. Line 2: state, account id, unread total.

**States.**

| State | Shows |
|---|---|
| One account | The screen is skipped; the calls screen shows a single avatar tile |
| Several accounts | The list, active one marked `accent` |
| A slot that was never paired | `not paired · Enter to pair` |
| A slot whose session died | `logged out · Enter to re-pair`, cached data still readable |
| Bridge unreachable | The list from the local cache, dimmed, the footer saying so |

**Keys.** `↑↓` moves the cursor, `Enter` switch to this account (the whole UI reloads from that account's store), `n` add an account (creates a slot, goes to 10.2), `Delete` remove the slot (confirm, says the session is destroyed), `r` reconnect, `l` log out (confirm).

**Data.** `account_list`, `account_logout`, `account_reconnect`. The protocol has no command for adding, removing or switching an account, so 10.3's `n`, `Delete` and `Enter` cannot be built yet and the card does not offer them.

**As built.** `accounts.rs` draws a centred card titled `accounts`, opened from the main menu: one row per account with its display name, and under it the state in words (`logged in`, `connecting`, `connected`, `disconnected`) and the number in the one shape every card prints. `r` reconnects the account under the cursor and `l` logs it out, asking twice because that ends a session. The footer says plainly that switching, adding and removing have no command behind them rather than showing keys that do nothing. The list is the daemon's own `account_list`, refreshed after a logout.

**Gaps.** These are accounts held by joney, not WhatsApp's linked-devices list. The screen is titled "Accounts" and says `these are the accounts joney holds, not the devices linked to your phone` in one `dim` line at the bottom.
### 10.4 Chat list

**Purpose.** The home screen. Everything starts here.

**Regions.**

```
┌─────┬────────────────────────────────────────────┐
│     │  ●  Meera                        9:41 pm  │  row: kind glyph, name, time
│     │     the last thing she said        ● 2     │  preview, badge
│     │  #  the news                       19/11   │
│     │     today's post                           │
└─────┴────────────────────────────────────────────┘
```

Row plan, two lines, fixed:

- Line 1: a space, the chat-kind glyph (`●` DM, `▸` group, `#` channel, `◐` status, `•` broadcast), a space, the name padded to the room the row sets aside for it, a space, the time right-aligned in the time column.
- The time column is one width for the whole page: the longest label on it (`Yesterday` is nine columns), never narrower than eight. Every row's time ends on the same column, and a short name does not pull its own time left.
- Line 2: three spaces, the preview (`dim`), then the unread badge (`accent`, a count, `999+` past a thousand, or `•` when the count is unknown), then ` muted` while a mute holds.
- A chat with a draft says `Draft: …` in place of its newest message. A chat whose preview the daemon has not sent says `no preview yet`, which is not the same as an empty conversation.
- Pinned chats sort to the top and carry no mark on the row: there is no pin glyph.
- Muted chats draw the badge `dim` rather than `accent` and end the row with ` muted`; a mute that has run out is not drawn at all.
- Presence is not drawn in the list. The open thread's header carries it.
- Archived chats are out of the inbox; `a` switches the list to the archive and back.
- When the window starts below the first chat its first row reads `more chats above`; when there are chats under it its last row reads `more chats below`. Each note costs a row, so the page is shrunk until the notes and the chats fit between them.

**States.**

| State | Shows |
|---|---|
| Empty | `no chats yet` centred, `Ctrl-N to start one` under it |
| Empty because of a label filter | `nothing in <label>`, `Ctrl-B for every chat` |
| Loading | No rows: the pane is empty until the first page of chats arrives, and it says nothing it cannot back up |
| Offline / reconnecting | The cached list, with the footer saying so |
| Preview not sent yet | `no preview yet` on line 2 |

**Keys.** Section 8.3. Plus `Space` opens the action menu for the selected chat.

**Data.** `load_chats` (`jid`, `name`, `last_message_time`, `archived`, `ephemeral_expiration`, `labels`), `labels` for filters and the built-in Unread/Groups/Favourites lists, the backend's own preview field for previews, `avatar` for DM avatars when the avatar column is on.

**Gaps.** Preview, unread count, pinned and muted state are all local or fetched per row, as 3.2 says. Sorting is client-side: pinned first, then `last_message_at` descending. The backend returns chats in `last_message_at` order; the UI re-sorts for pinning and must not trust the incoming order.

### 10.5 Conversation

**Purpose.** Read and act on one chat.

**Regions.**

```
┌──────────────────────────────────────────────────────────────┐
│ Meera  last seen 9:41 pm                       3 new below · G│  header, 1 row
│ ──────────────────────────────────────────────────────────── │
│   15/11/2023                                                 │  date divider, 1 row, dim
│   9:38 pm                                                    │  head row: time, and a name
│   shipped the build                                          │  body, wrapped
│  ┌─────────────────────────────────────────────────────────┐ │
│  │ the words being answered                                 │ │  quote block, 1..3 lines
│  │ here they are                                            │ │
│  └─────────────────────────────────────────────────────────┘ │
│  👍 2  ❤️ 1                                                  │  reactions, dim
└──────────────────────────────────────────────────────────────┘
  composer: reply bar (optional) + input + hint line
```

- **Header.** One row: the chat name cut to its room, then the dim slot, then `N new below · G` at the right edge while messages have arrived under the reader. The dim slot carries what is known, in this order and separated by `·`: presence (`online`, `last seen 9:41 pm`), `muted` while the mute holds, `disappearing 24h`, or `loading…` while the first page is on its way.
- **Date dividers.** One row, `dim`, left-aligned two spaces in, only where the day changes and above the first message of the loaded window.
- **Stacking.** When a day line and the unread line fall on the same message, the day line comes first, then `unread messages`, then the message's own head row. The frame draws them in that order and the index counts them in that order, so a message is measured on the same rows it is drawn on.
- **Head row.** Every message has one: a space, then its time, and before the time the sender's name where the name carries information. The tick for an own message sits at the end of the same row.
- **Sender names.** Drawn in groups and broadcast lists only, and only on the first message of a run: the same sender, in the same direction, continuing from the message above. A one-to-one chat draws no name, and an own message never draws one, because the tick already says whose it is.
- **Message grouping.** Consecutive messages from one person share one name, not one row: every message keeps its own time. A run breaks when the sender changes, when the direction changes, and at a day divider.
- **Own messages.** No sender name. Body aligned left like everyone else (a terminal is not a phone) with `bubble_self` background and the tick at the end of the head row: `✓` sent, `✓✓` delivered or read, `✓✓♪` played, `✗` failed.
- **Body rendering per kind.** text: wrapped, up to 12 lines then `… 4 more lines · Enter to expand`. image/video/gif: half-block tile 40x12 cells max, caption under. sticker: 16x8 tile, no caption. voice: `▁▂▅▃▂` waveform, duration, `▶`. audio: filename, duration, `▶`. document: filename, size, `↓`. location: name, coordinates, `Enter` for a text map. contact: name, phone, `Enter` to message. poll: the question, then one row per option with `●` for a vote this account cast and `○` for one it did not, then `your answer, not the counts: a linked device is not told them`. system: centred `dim` line, no bubble. call: `☎ missed voice call` as a system line, with duration when known.
- **Quote block.** 1 to 3 lines, `│` bar in `dim`, sender name then the quoted body in `dim`.
- **Reactions.** One line under the message: emoji and count, `dim`, `accent` when the account is among the reactors.
- **Loading a channel's posts.** A channel with nothing cached offers `enter  load the last posts` rather than an empty thread, because a channel's history is asked of the server and not of the store.
- **Channel counters.** One row under a channel post: `42 views · 1 forward`, `dim`, singular and plural. Views are reported to a channel's admins only, so a zero is left out rather than claimed and a post with neither number gets no row at all. The numbers are asked for when the channel opens and refreshed when a post arrives; they are not stored, because a stored view count is stale the moment it lands.
- **Edited.** The thread draws no mark of its own: an edited message is its new words, and the edit history is in the info card (`edited`, then `10 earlier versions`). A `(edited)` suffix in the thread would be a row the index has to count and the frame does not draw, so a builder should not add one without deciding that.
- **A receipt that is not the message's own.** The info card says `an incoming message borrows no receipt`: a message that arrived carries no tick, whatever the message above it says, because a tick is about something this account sent.
- **Revoked.** `You deleted this message` / `This message was deleted` in `faint` italic-ish (use `dim`), the row stays in place.
- **Unread divider.** One row above the first message that was unread when the chat opened: ` unread messages`, `accent`, bold. It stays put while the chat is open.
- **More history above.** When the store has more history than it has handed over, the thread's first line reads `older messages above · pgup`, or `older posts above · pgup` in a channel. It is drawn only while the view is at the top, and the index counts it, so the day dividers, the unread divider, the photo rows and the cursor all land on the lines they are drawn on.

**States.**

| State | Shows |
|---|---|
| Loading (cached exists) | The messages it already has; nothing is announced, because the page is readable |
| Loading (nothing cached) | `loading messages…` centred in the body |
| Empty chat | `no messages here yet` centred in the body, composer focused |
| Offline | Cached messages, the footer saying so, composer still accepts and queues |
| Reconnecting | Same, and the footer says `connectingâ€¦` |
| Load older in flight | `loading older posts…` in a toast; no row inserted |
| Nothing older on this device | `nothing older on this device` in a toast when pgup is pressed at the top of what the store holds |
| Nothing older to ask for | `no older posts to ask for` when a channel's history is asked of the server and it has none |
| Load older failed | Toast `couldn't load older messages`, `Ctrl-R` retries |
| Media failed | The tile becomes `couldn't load · r to retry` inside the message, not a toast |
| Message not found (jump target) | `that message isn't in this chat any more` toast |
| No permission (announcement group, not admin) | Built. `group_info` carries `is_announce` and each participant's `is_admin` and `is_super_admin`, so once the group card has been asked for that chat the client knows both halves of the rule. When the group limits posting to admins and the account is not one, the box takes no keys and reads `Only admins can post here` in place of `Write a message`. Before that answer arrives the box behaves as it always did, because the client has nothing to judge by and will not guess |

**Keys.** Section 8.4.

**Data.** `load_messages{chat_jid, limit: 50}` (returns newest-first; the UI reverses for display), `load_older` for older, `mark_read`, `mark_played`, `download_media`, `typing` for typing.

**Gaps.** Ticks before any receipt event are `sent` only. Edits made before Joney's first run are unmarked (3.2). A delete-for-me removes the row entirely rather than leaving a tombstone, because that is what it means. The header does not draw a member or subscriber count: the protocol carries no count for the open chat, only the group card's roster.

### 10.6 Search

**Status: one search card, two scopes.** `Ctrl-F` opens it, from a thread and from the list. With a chat open it searches that chat; with none open it searches every chat on the device, which is the global mode described below. Both are the same card: a query line, rows, and a note. The every-chat mode draws its hits grouped under the chat they came from, newest first within each chat, each group headed by the chat's name and how many of its messages matched, and `Enter` opens that chat at the message, loading the page around it, because a hit is usually older than the page a chat opens on. The note says how many messages were looked at, since the search covers only what has been synced. **The find line, as built.** `Ctrl-F` in a chat opens it. The header's slot under the name carries the query and `n of m` while it is open; `Enter` asks the chat's own index; `n` and `N` walk the matches oldest first and land on each, round the end the way the web does; `Enter` again goes back to the query, and `Esc` puts the line away. While the line has results the thread draws only those messages, with the day chips of the ones it draws, and `Esc` brings the whole thread back. The term the line is on is drawn in the accent inside the bubble. A search over every chat is grouped by chat, and the cursor steps over the group headings rather than landing on them. `Ctrl-Shift-F` opens that card from inside a chat as well. A terminal that cannot report shift with a control key sends plain `Ctrl-F`, which is why that one still works on its own.

**Two modes, one visual language.** Both read the backend's local index, so both are instant and both work offline.

**In-conversation (`Ctrl-F` in the thread).** A search line appears under the header and the thread filters to matching messages, term highlighted in `accent`, with `3 of 12` and `n`/`N` moving between matches and scrolling to each. `Esc` clears and restores the unfiltered thread. The query is scoped to the open chat, but not to the loaded window: the index covers everything the backend has stored for that chat, so a match 8,000 messages back is found and loads its page around itself.

**Global (`Ctrl-Shift-F`).** A full-pane overlay: query line, then results grouped by chat, newest first within each chat.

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
│ 3 results in 12,480 messages on this device · esc to close    │
└──────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Idle | `type to search` and the scope line |
| Searching | Results stream in; the footer shows the count so far |
| No results | `nothing matches "invoice"` and the exact scope: `searched 12,480 messages on this device` |
| Index still building | `indexing 34% · older messages may be missing` in the footer, results shown anyway |
| Index unavailable | `search needs the local index, which isn't ready` and `Ctrl-R to rebuild` |
| Offline | Works normally. The index is local, and the footer says nothing about the network |
| Query too short | One character searches; no minimum is imposed |

**Keys.** `Enter` jumps to the message in its chat and selects it, `↑↓` moves the cursor move, `Tab` switches between hit groups, `Ctrl-G` next group, `Esc` closes.

**Data.** `search{query, chat_jid?, limit}`, `index_status{}`, `Backlog` when a jump needs a page the UI does not hold.

**Gaps.** None, but the scope is honest: the index covers what has been synced to this device, not WhatsApp's entire history on the phone. The footer states the number of messages searched, which is the only honest way to present it.

### 10.7 Composer

**Purpose.** Everything about writing and sending.

**Regions.** Pinned to the bottom of the thread, 3 rows when idle and up to 8 when the text grows.

```
│ reply to rahul: send me the logs                      ⌫ cancel │  reply bar, only with context
│ rahul: shipped the build, here are the logs▌                    │  input, grows to 5 lines
│ enter send · alt-enter newline · ctrl-e emoji                   │  hint line, dim
```

- **Reply bar.** 1 row, `dim`, shows `reply to <name>: <first 40 chars>`, `⌫` or `Esc` cancels it.
- **Input.** Wraps at the pane width. Grows one row per line up to 5 rows, then scrolls internally. The cursor is the terminal cursor, at the insertion point.
- **Hint line.** Contextual: default is the send/newline hint; in edit mode it is `editing · enter save · esc cancel`; with a pending attachment it is `1 attachment · enter send · ctrl-o add another · esc remove`.
- **Edit mode.** Editing a message replaces the input content, the reply bar becomes `editing your message`, and the original message is dimmed in the thread with a marker.

**States.**

| State | Shows |
|---|---|
| Empty | Placeholder in `faint`: `message <chat name>` |
| Draft restored | The draft text, and `draft restored` in a toast once |
| Sending | Message already in the thread with `◌`; input cleared immediately |
| Queued (offline or pacing) | `queued · sends when connected` in a toast, count on the right |
| Send failed | The row turns `danger`, the input is refilled only if the user asks with `Enter` on the failed row |
| Too long | `WhatsApp's limit is 65,536 characters` and the counter appears at 60,000 |
| Attachment too big | `that file is 68 MB, the limit is 50 MB` from `app_info` |
| Not allowed | Announcement group and not admin: input replaced by `only admins can post here` |
| Rate limited | `pacing · next in 6s` right-aligned, input stays usable, messages queue |

**Keys.** Section 8.5.

**Data.** `send_text` (`message`, `reply_message_id`, `mentions[]`, `duration`), `typing` for typing, `app_info` for limits, a rate-limited error code for pacing.

**Gaps.** There is no delivery guarantee beyond what receipts report; a queued message that fails after a reconnect is reported once, not retried silently. Mentions are not built: `send_text` carries an empty `mentions[]` on every send, so an `@` typed into a group message notifies nobody, and the hint line does not offer one until it does.

### 10.8 Emoji, sticker and GIF pickers

**One overlay type, three datasets.**

**Emoji (`Ctrl-E` or `:` shortcode).** 8 columns of emoji at 2 cells each, 6 rows visible, a search line, and a recent row of 8 on top. `↑↓` moves the cursor move by row, `h/l` by cell, `Enter` insert at the cursor, `Tab` cycles category, `Esc` close. Search accepts `:fire` and plain words (`fire`, `laugh`) against a bundled name table. The table ships in the binary, roughly 1,800 emoji, no network.

**Sticker (`Ctrl-S`).** A grid of stickers seen in this chat and in recent chats, 4 per row, each 8x4 cells. First frame only. `Enter` sends immediately (stickers are not captioned). A `+` tile opens the file browser filtered to `.webp`, `.png`, `.jpg`, `.gif`; the backend converts on send.

**GIF (`Ctrl-G`).** WhatsApp's GIF search is a client-side provider, not a session feature (3.2), so the picker is a **library**, not a search: GIFs previously sent or received in this chat and in recent chats, plus files from disk. A footer line states this plainly: `gifs come from your own history and files · whatsapp's gif search isn't available here`. Selecting one sends the file through `send_media{kind: video}`; the footer also says it will arrive as a looping video.

**States.** Loading (sticker grid first paint): empty grid, footer `loading stickers…`. Empty: `no stickers in this chat yet` / `+ to send one`. Error: toast, grid keeps what it had.

**Data.** `send_media{kind: sticker}`, `send_media{kind: video}`, `app_info` limits.

### 10.9 Attach and file browser

**Purpose.** Sending a file, image, video or document.

**Regions.** The file browser is a full overlay: 3 columns at ≥ 100 wide (path, entries, preview), 1 column below.

- Path line at the top, editable, with `~` expansion and Tab completion.
- Entries: directories first, then files. Each row: glyph by type, name, size, modified date in 12-hour form.
- Preview column: for an image, the half-block tile; for text, the first 12 lines; for anything else, size, type, and nothing else.

**States.** Loading a directory (fast, local): no announcement under 100 ms, `reading…` in a toast beyond that. Permission denied: `can't read that folder` in the path line, previous directory kept. Empty folder: `empty`. Selected file too large: the confirm says so before sending.

**Flow.** `Enter` on a file opens a small confirm strip under the browser: `send report.pdf (2.1 MB) as a document · ctrl-o to add another · enter to send`. Images get a caption field; documents do not. `Enter` on a directory descends.

**Keys.** `↑↓` moves the cursor, `h` up a directory, `l` or `Enter` into, `/` filter, `Space` select multiple (up to 10), `Enter` send, `Esc` close.

**Data.** `send_media{kind: document}`, `send_media{kind: image}`, `send_media{kind: video}`, each with `caption`, `reply_to` and `view_once` where the session supports it.

### 10.10 Voice notes

**Record.** `Ctrl-R` in the composer starts recording: the composer's hint line becomes a recording strip with a live level meter (8 cells, 8 fps, only while recording), the elapsed time, and `enter send · esc cancel · ctrl-r stop`.

- Minimum duration 1 s; under that, `too short` and nothing is sent.
- Maximum from `app_info`'s `max_file_size`; the strip warns at 80% of it.
- On send: the backend posts the file with `ptt=true`, which needs an ogg/opus encoder in the backend. If the backend reports the encoder is unavailable, the strip says `joney can't encode voice notes · send as audio file?` and `Enter` sends it as a normal audio file.

**Playback.** `Enter` on a voice note starts it: the waveform fills left to right in `accent`, the duration counts down, `Space` pauses, `Esc` stops. Playing sends `mark_played` once, which is what turns the blue mic into a played receipt for the sender. Only one audio plays at a time; starting another stops the first.

**States.** Recording, too short, transcoding, uploading (`uploading 40%`), playing, paused, played, unavailable (expired media: `this voice note expired`).

**Data.** `send_media{kind: voice}` with `voice_note: true`, `download_media`, `mark_played`.

### 10.11 Media viewer

**Purpose.** Looking at one thing properly.

**Image.** Full pane minus the footer. The image is drawn as large as fits, preserving aspect ratio, at 2 pixels per cell. `+`/`-` step through three zoom buckets (fit, 1x cells, 2x cells), each a separate decode at that bucket's size and each cached separately. `o` opens the original in the OS viewer. Caption, sender, and time in a toast.

**Video.** No playback. Poster frame if present, duration, size, `o` opens the OS player, `y` copies the path.

**Document.** Metadata block (name, type, size, sender, time) and, when the backend has text extraction for text-ish types, the first 200 lines in a scrollable pane. `o` opens it, `y` copies the path, `s` saves it to a chosen directory.

**Location.** No map tiles. Name, address, coordinates, and `o` opens the coordinates in the OS map handler.

**Contact.** Name, phone, and `Enter` opens a chat with them (`contact_check` first; if not on WhatsApp, say so).

**States.** Downloading (`downloading 62%` in a toast, the pane shows the placeholder tile), failed (`couldn't download · r to retry`), expired (`this media is no longer available`), unsupported (`can't preview this type · o to open it`).

**Data.** `download_media` returns `file_url` under the media cache; the backend fetches and caches it, the UI reads the local path.

### 10.12 Message actions and message info

**Actions.** `Space` on a message opens a menu titled `message`, the message quoted at the top, one row per action, `↑↓ choose · enter does it · esc closes`:

```
│ “the invoice is late”                    │
│──────────────────────────────────────────│
│ f  forward                               │
│ c  copy the text                         │
│ i  info                                  │
│ +  react                                 │
│ o  download the file                     │
│ v  vote on the poll                      │
│ p  say the voice note was played         │
│ j  jump to the message it replies to     │
│ e  edit the text                         │
│ d  delete from this device               │
│ 3 more actions                           │
```

The rows are the actions this message can take: a photo has `download the file`, a poll has `vote on the poll`, a voice note has `say the voice note was played`, a reply has `jump to the message it replies to`. What does not fit on the card is counted - `3 more actions` - never dropped silently. Destructive actions route through a confirm (7.3).

**Info.** An overlay titled `message info`: who sent it and when (`you  5:30 am`), the receipt in words (`delivered`), then `not starred` and `edited` as they apply, the text, and the edit history (`10 earlier versions`, each version's text, `and 5 older versions`, `esc closes`). It does not draw the message id or the sender's jid: the client holds both and the card does not show them, and a builder should decide what copying one means before adding it.

**Data.** `react`, `star`, `forward`, `edit`, `revoke`, `delete_local`.

### 10.13 Polls

**Purpose.** Creating a poll, voting in one, and reading results. One surface, three modes.

**Compose.** `P` in the list in the composer when the input is empty opens the poll dialog, 56 columns:

```
┌ New poll ───────────────────────────────────────────┐
│ question                                            │
│   lunch on friday?                                  │
│                                                     │
│ options                            (2 to 12)        │
│   1  pizza                                          │
│   2  biryani                                        │
│   3  ▏                                              │
│                                                     │
│ answers per person   1  ‹ ›      only one answer    │
│                                                     │
│ ctrl-enter send · enter next option · esc cancel     │
└─────────────────────────────────────────────────────┘
```

- `Enter` on a non-empty last option adds a new one. `Backspace` on an empty option removes it, never below two.
- `up to two` (the card asks "how many may one person pick? 1 or 2") steps 1 to 12 with `space` picks the option under the cursor or `+`/`-`; the hint under it changes with the value (`only one answer`, `up to 3 answers`).
- `enter` sends the vote sends. It is disabled, with the reason in the hint line, until the question and two options are non-empty.
- The poll is sent as a message in the chat, so it appears optimistically like any other send.

**Vote.** `Enter` on a poll message opens it full width, 60 columns:

```
┌ lunch on friday? ───────────────────────────────────┐
│ rahul · 2 answers allowed                           │
│                                                     │
│ ▇▇▇▇▇▇▇▇▇▇▇▇  pizza                        6  55%  │
│ ▇▇▇▇▇▇▇▇      biryani                      4  36%  │
│ ▇             momos                         1   9%  │
│                                                     │
│ x select · enter submit · esc close                 │
└─────────────────────────────────────────────────────┘
```

- Options the account voted for carry a `✓` and `accent` on their bar.
- `x` toggles the option under the cursor. Selecting more than `max_answers` moves the oldest selection off rather than refusing the key, and says `up to two` once in the hint line.
- `Enter` submits the current selection, or withdraws the vote if nothing is selected. The bars update optimistically and revert on failure.
- Voter names: `v` expands the voter list under an option, loaded on demand. If the backend has no voter list for a poll, `v` is absent rather than empty.

**Results on the message itself.** In the thread, a poll renders as the question, then up to 3 option rows with a compact bar (12 cells), count and percentage, and `more options`. A closed poll says `0 votes` when the card has a count of none, and `this device is not told the vote counts` when the bridge does not report them. A poll the account created says `more options` when the card has more than it can show in `dim`.

**States.**

| State | Shows |
|---|---|
| Composing, invalid | Send disabled, reason in the hint line |
| Sending | The message in the thread with `◌` |
| Send failed | Row turns `danger`, `that answer is N characters, and an answer takes at most 100` for a vote that cannot be sent, the dialog is gone but the draft is kept in the composer |
| Voting | Bars update immediately, `space picks · enter sends · esc closes · N of M` in a toast for the round trip |
| Vote failed | Bars revert, toast `this device is not told the vote counts` |
| No votes yet | `no votes yet` under the question, bars at zero |
| Closed | `0 votes` when the card has a count of none, and `this device is not told the vote counts` when the bridge does not report them, bars frozen, `x` does nothing and says so |
| Loading voters | `this device is not told the vote counts` in a toast, the list keeps its previous content |

**Keys.** Compose: `Enter`, `Backspace`, `Tab` between fields, `enter` sends the vote send, `Esc` cancel. Vote: `↑↓` moves the cursor, `x`, `Enter`, `v`, `Esc`.

**Data.** `send_poll{chat_jid, question, options[], max_answers}`, `poll_vote{chat_jid, message_id, options[]}` (empty array withdraws), `poll` on `Message`, `ReactionChanged`-style updates arrive as `MessageEdit` carrying new poll counts.

**Gaps.** None for polls. They are fully available.

### 10.14 Contact info

**Built.** contact.rs, from a direct chat's menu: a 34-column card with the name shown at once while contact_info is asked, the number from the answer, and m//y/l/x/esc. There is no c: calls are refused by the daemon, so the card does not advertise them.

**Purpose.** Who am I talking to.

**Regions.** The info card, 34 columns.

```
┌────────────────────────────────┐
│           ▛▀▀▀▜                │  avatar tile 8x4, or initials
│           ▙▄▄▄▟                │
│          Rachael               │
│         +91 98765 43210        │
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

**States.** Loading (`loading…` in a toast, the name from the chat row shown at once). No about (`no about`). No avatar (`initials`). Blocked (`blocked · b to unblock` in `danger`). Not on WhatsApp (`not on whatsapp` where the presence line is). Business (`business account` plus `view profile` when the backend returns business data).

**Keys.** `m` message, `c` call, `b` block/unblock (confirm), `l` labels, `x` clear chat (confirm), `y` copy number, `Esc` close.

**Data.** `contact_info{jid}` (name, about, presence, business), `avatar{jid}` (the picture, kept as a 32x32 blob, 5.9), `contact_check{jid}`, `business_profile{jid}`, `block{jid}` / `unblock{jid}`.

**Gaps.** No common-groups list: a linked device is not given the intersection cheaply, so that section is absent rather than empty.

### 10.15 Group info

**Purpose.** What this group is, before touching it.

**Regions.** The info card, or a full screen when the pane is narrow.

```
┌────────────────────────────────┐
│           ▛▀▀▜                 │
│           ▙▄▄▟                 │  group art, or initials
│        Design crew             │
│     12 members · 2 admins      │
│ ────────────────────────────── │
│ topic                          │
│   weekly planning, thursdays   │
│ ────────────────────────────── │
│ muted until 9:41 pm    ⚑ pin │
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
│ a admin panel · i invite       │
│ e edit · L leave               │
└────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Loading | Name and counts from the chat row, `loading members…` in a toast |
| Empty topic | `no topic` and `e to add one` |
| Pending requests | `3 waiting` row in `warn`, `Enter` opens 10.16's request list |
| Not a member any more | `you're no longer in this group`, pane read-only |
| Restricted info | `only admins can see the member list` where the list would be |
| Member without a name | Phone digits when known, else `member ··1234` from the JID's tail, never a raw `@lid` |

**Keys.** `a` opens the admin panel (10.16), `i` invite link (show and copy), `e` edit menu (name, topic, photo), `L` leave (confirm), `↑↓` moves the cursor scroll, `Enter` on a member opens their contact info, `Esc` close.

**Data.** `group_info{jid}`, `group_participants{jid}`, `group_invite{jid}`, `GroupSet`, `GroupAdd`, `GroupRemove`, `GroupPromote`, `GroupLeave`, `GroupInvite`, `group_leave{jid}`.

### 10.16 Group admin

**Purpose.** Every administrative action, each with the confirmation it deserves. This is a full screen, not a pane: 72 columns, sections stacked, one line per action with its current value on the right.

```
┌ Admin · Design crew ────────────────────────────────────────┐
│ members                                                     │
│   a  add members                              3 selected   │
│   r  remove members                                         │
│   p  promote to admin                                       │
│   d  demote to member                                       │
│   j  join requests                                  3 waiting│
│ ─────────────────────────────────────────────────────────── │
│ settings                                                    │
│   n  name                              Design crew          │
│   t  topic                        weekly planning, thurs…   │
│   h  photo                            set  ·  clear         │
│   l  locked                    off  ·  admins edit info     │
│   s  announce                  off  ·  admins post only     │
│   m  member add mode           all members can add          │
│   q  join approval             off                          │
│   x  disappearing messages     24 hours                     │
│ ─────────────────────────────────────────────────────────── │
│ invite                                                      │
│   i  invite link                       chat.whatsapp.com/…  │
│   v  revoke link                                            │
│   c  copy link                                              │
│ ─────────────────────────────────────────────────────────── │
│ e export participants as csv · L leave group                │
└─────────────────────────────────────────────────────────────┘
```

**Action and confirmation table.** Every action below names its confirmation, because "did I just remove a member or add one" is the kind of mistake that cannot be undone quietly.

| Key | Action | Confirmation |
|---|---|---|
| `a` | Add members | Contact picker, multi-select, then `add 3 people to Design crew?` with a `send invites instead` option when the phone refuses a direct add |
| `r` | Remove members | `Remove rahul from Design crew? They keep their history.` Danger button |
| `p` | Promote | `Make priya an admin? Admins can remove members and edit the group.` |
| `d` | Demote | `Make priya a member? They lose admin rights immediately.` |
| `j` | Join requests | A list, `Enter` approves one, `r` rejects, each action confirmed once per person |
| `n` | Name | Prompt, 1 to 25 characters, `rename to "…"?` |
| `t` | Topic | Prompt, up to 512 characters, counter in the corner |
| `h` | Photo | File browser filtered to images, square crop preview in the confirm |
| `l` | Locked | Toggle, no confirm, the row's value changes and a toast confirms |
| `s` | Announce | Toggle. Turning it on confirms: `Only admins will be able to post.` |
| `m` | Member add mode | Menu: all members, admins only |
| `q` | Join approval | Toggle. Turning it on confirms: `New people will need approval to join.` |
| `x` | Disappearing | Menu: off, 24 hours, 7 days, 90 days. Confirms: `New messages will disappear after 24 hours.` |
| `i` / `c` | Invite link | Shows the link, `c` copies. No confirm |
| `v` | Revoke link | `Revoke the invite link? Anyone with the old link can no longer join.` Danger |
| `e` | Export participants | Writes a CSV, shows the path, no confirm |
| `L` | Leave | `Leave Design crew? You'll stop receiving messages from this group.` Danger |

**States.**

| State | Shows |
|---|---|
| Not an admin | The screen opens read-only: settings rows `faint`, admin keys explain `only an admin can do this` (the client does not yet know whether the account is one, so a refused call says it) in a toast, `L` and `c` still work |
| Action in flight | The row shows `…` in `dim` on the right; the rest of the screen stays usable |
| Action succeeded | Row updates in place, toast with the result |
| Action refused by WhatsApp | Toast with the reason, the row reverts |
| Invite link not readable | `only an admin can read the link` where the link would be |
| Photo upload too big | `a file over the limit is not attached` in the confirm, before upload |
| Requests list empty | `nobody is waiting to join` |

**Keys.** As the table, plus `↑↓` moves the cursor to move, `Enter` to activate, `Esc` back to group info.

**Data.** `GroupSet`, `GroupAdd`, `GroupRemove`, `GroupPromote`, `GroupLeave`, `GroupInvite` for every setting, `group_add` (with `send_invite`), `group_remove`, `group_promote`, `group_demote`, `group_requests`, `group_request`, `group_invite`, `group_revoke_invite`, `group_leave`, `group_export`.

**Gaps.** None. Every action here is achievable.

### 10.17 Communities

**Purpose.** Read a community: its announcement group and its sub-groups.

**Regions.** A full screen at 60 columns. Parent group header with name, description and member count; then the announcement group; then sub-groups, each a row that opens as a chat.

**States.**

| State | Shows |
|---|---|
| Loading | `loading community…` |
| Not a community | `this is a normal group` and a link to 10.15 |
| No sub-groups | `this community has no groups yet` |
| Restricted | `only admins can see the member list` where the list would be |
| Read-only notice | Always present, one `dim` line at the bottom |

**Keys.** `↑↓` moves the cursor, `Enter` open a group as a chat, `Esc` back.

**Data.** `community_info{jid}`, `group_info` for the parent and each child.

**Gaps.** Creating a community, adding or removing its groups, and community-level admin are not available to a linked device (3.2). The screen says `read-only` in its header instead of offering controls it cannot honour.

### 10.18 Channels

**Built.** channel.rs, from the main menu: the directory from channel_directory, c starts a channel and enter creates it, enter on a row opens the channel's chat, and a channel chat's menu carries Channel info filled from channel_info.

**Purpose.** Following and reading channels.

**Regions.** Calls section 2. The list is channels: name, follower count, last post time, and ` muted` in words when the mute still holds. The thread is the channel: posts as messages, reaction counts under a post, and the counter row (`42 views · 1 forward`) with forwards whenever there is a number and views only when WhatsApp reports them, which it does only to a channel's admins.

**The channel card** (built, `channel.rs`) draws: the name, `<n> followers, verified by WhatsApp` when it is, the description, `enter  load the last posts`, `f follow · u unfollow · m mute`, and the invite code as `invite <code>`.

```
│ Design Weekly · 48.2k subscribers            ⌦        i    │
│ ──────────────────────────────────────────────────────────── │
│                    12 December                               │
│  new drop: the winter set                                    │
│  four pieces, all in the store now                           │
│  👍 214   ❤️ 88                           2.1k views        │
```

**Channel info card.** Name, description, subscriber count, verification, invite code, mute toggle, follow/unfollow, and `owned` with an `edit` action when this account created it.

**Find channels: the directory is built, without a search line.** The main menu's `Channels` row opens it (`Act::Channels` asks `ChannelDirectory` with no view, no query and no cursor), it lists the channels this account follows, `Enter` opens one, and `n` starts creating a channel. Not built, and nothing on screen advertises it: a search line, the `view` row of chips (Recommended, Trending, Popular, New, Featured - the command is always sent with `view: None`), category filters, and paging on the cursor. So a channel this account does not already follow cannot be found from the client yet. That is a daemon gap, not a client one: `channel_directory` answers only `view: subscribed`, refuses every other view with the reason that searching all channels needs the directory cursor, and ignores `query` outright (see Missing on the daemon). `Ctrl-F` opens the every-chat search, not this card.

**States.**

| State | Shows |
|---|---|
| Loading | `loading channels…` |
| No channels | `you don't follow any channels` / `ctrl-f to find some` |
| Channel with no posts | `no posts yet` |
| Directory needs a filter | `pick a country or search by name` |
| Directory empty | `no channels match "football"` |
| Paging | `loading more…` at the bottom of the list, never a toast |
| Followed or muted | Row updates in place, toast confirms |
| Post reaction attempted | `reactions on channels can't be sent from a linked device` in a toast, nothing else happens |

**Keys.** `f` follow/unfollow, `m` mute, `i` info, `Enter` open, `Ctrl-F` directory, `↑↓` moves the cursor, `Esc`.

**Data.** `channel_info`, `channel_messages`, `channel_follow`, `channel_mute`, `channel_directory`, `channel_update`.

**Gaps.** Reacting to posts is unavailable (3.2); counts are shown instead. Views are only reported for channels the account owns, so non-owned channels show no view count at all rather than a zero.

### 10.19 Creating and owning a channel

**Purpose.** The surfaces a channel owner needs, since creating one is achievable.

**Create.** `n` in the channel section opens a 52-column dialog: name (required, 1 to 25 characters) and description (optional, up to 512). `enter` sends the vote creates. On success the channel is opened and its info card says `you own this channel`.

**Owner panel.** `e` on an owned channel opens a panel: rename, change description, change the picture, copy the invite link, and a `views` summary for recent posts. Each edit is a prompt or a file browser, saved on `Enter`, confirmed by a toast and the value changing in place.

**States.**

| State | Shows |
|---|---|
| Create: name empty | `enter` sends the vote disabled, `a name is required` in the hint |
| Create: terms not accepted | `WhatsApp needs you to accept channel terms in the app first`, with the app's exact wording, and the dialog stays open |
| Create: failed | Toast with the reason, dialog stays open with the text intact |
| Owner edit in flight | The row shows `…`, the rest stays usable |
| Not the owner | `only the owner can edit this channel` |

**Keys.** `n` new, `e` owner panel, `Enter` save, `Esc` cancel.

**Data.** `channel_create{name, description}`, `channel_update{id, name?, description?}`, `channel_info`.

**Gaps.** None for creating and editing. Deleting a channel is not exposed and is not offered.

### 10.20 Status

**Built, posting only.** status.rs, from the main menu: a text status or a photo by path ( on an empty line asks for one), enter posts through send_status, and the composer says nothing about who will see it because that is the phone's status privacy. Other people's statuses are refused on a linked device (see the gaps at the end).

**Purpose.** Post a status, and manage what you posted.

**Regions.** Calls section 2, status item.

```
┌ Status ─────────────────────────────────────────────────────┐
│ text status                                                 │
│ ┌─────────────────────────────────────────────────────────┐ │
│ │ type your status…                                       │ │
│ └─────────────────────────────────────────────────────────┘ │
│ background  ▮ ▮ ▮ ▮ ▮ ▮    font  ▾    a attach image        │
│                                                             │
│ your posts                                                  │
│   24 Dec 9:41 pm   text    "shipping day"        d delete   │
│   23 Dec 8:12 pm   image   winter-set.jpg        d delete   │
│ ─────────────────────────────────────────────────────────── │
│ viewing other people's statuses isn't possible from a       │
│ linked device. posting and deleting yours are.              │
└─────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Empty text | Post disabled, `write something or attach a picture` in the hint |
| Too long | Counter appears at 600 characters, limit 700, post disabled past it |
| Posting | `posting…` in a toast, the button text becomes `posting` |
| Posted | Row appears at the top of your posts with the right time |
| Failed | Toast with the reason, text kept |
| Media too large | Size checked before upload, message names both numbers |
| Deleting | Confirm: `delete this status? it disappears for everyone who hasn't seen it.` |
| Expired | Posts older than 24 hours drop off the list on their own; no tombstone |

**Keys.** `Enter` post, `a` attach, `Tab` move between background, font and attach, `d` delete the selected post (confirm), `↑↓` moves the cursor, `Esc`.

**Data.** `send_status{kind, text?, path?, background?, font?}`, `delete_status{post_id}`, `StatusChanged` events.

**Gaps.** Viewing others' statuses and view counts are unavailable (3.2). The screen states it once, at the bottom, in `dim`.

### 10.21 Calls

**Purpose.** A declared surface, visibly unsupported in this build.

Calls exist in the protocol as 1:1 voice, beta. The voice media path is a large piece of work on its own, and it is not part of this build. The surface exists anyway, because a WhatsApp client that silently has no calls is more confusing than one that says what it is.

**Incoming call.** A band across the top of the frame, `warn`:

```
│ ☎  rahul · incoming voice call · calls aren't supported yet · ctrl-d decline │
```

`Ctrl-D` declines. Nothing else is offered. There is no ringing screen, no answer button that would fail after the user pressed it, and no audio that pretends to connect.

**Call log.** The calls screen lists recorded calls: name, time, `missed` in `danger`, duration when known. `Enter` on a row says `calls aren't supported yet` in a toast.

**States.** Missed while away (a row appears in the log, no toast), declined (row appears), unsupported action attempted (one footer line), calls disabled by the backend (`calls are disabled in this build` in the log's footer).

**Keys.** `Ctrl-D` decline, `↑↓` moves the cursor, `Enter` (explains), `Esc`.

**Data.** `CallState` events, `call_log`, `call_reject`. The start, answer and hangup commands exist in the contract and return `unsupported` until the media path lands.

**Gaps.** Everything except declining and reading the log. Written on screen, once, in the band and in the log footer.

---
### 10.22 Settings

**Built.** settings.rs, from the main menu: privacy_get and profile_get fill it, up and down choose a row, and enter writes that row's next value through privacy_set.

**Status: read-only, and it says so.** The card is titled `settings`. While it is still asking it says `asking the server who this account is…` and `asking the server…`; once it has an answer it draws this account's settings as they are and one line: `read-only: this account's settings are changed in WhatsApp`. There is no field to edit, because the bridge exposes `GET /user/my/privacy` and little else.

**Purpose.** Everything configurable, with the line between what WhatsApp owns and what Joney owns drawn on every row.

Calls section 4. Left column: sections (Profile, Privacy, Notifications, Appearance, Storage, Accounts, Presence, Calls, About). Right: the section's fields. Every row shows its owner: `whatsapp` for things the session writes, `joney` for local settings, `read-only` where nothing can write.

**States.**

| State | Shows |
|---|---|
| Loading | `loading settings…` |
| Unsaved changes | `unsaved · ctrl-s` in a toast |
| Save failed | `couldn't save: <reason>` in the row and the footer, value reverted |
| Read-only row focused | `this is read-only` in a toast, no toggle responds |
| No account | Sections that need one are `faint` with `not connected` on the right |

**Keys.** `↑↓` moves the cursor, `Enter` edit or toggle, `Ctrl-S` save a text field, `r` reset a row to default, `Esc` back.

**Data.** `profile_get`, `privacy_get`, `account_list`, plus Joney's own settings file.

### 10.23 Profile and photo

**Purpose.** Your own identity as other people see it.

**Regions.** The Profile section, 60 columns.

```
┌ Profile ────────────────────────────────────────────────────┐
│      ▛▀▀▀▀▜                                                │
│      ▙▄▄▄▄▟         +91 98765 43210                         │
│                     rahul@ s.whatsapp.net                   │
│                                                             │
│   name          rahul                              edit     │
│   about         building things                    edit     │
│   photo         set                                change   │
│                                                     remove  │
└─────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| No photo | Initials tile, `photo  not set`, `change` becomes `set` |
| Editing a field | Inline input on the row, `Enter` save, `Esc` cancel |
| Name empty | `a name can't be empty`, save disabled |
| About too long | Counter at 130 characters, limit 139 |
| Photo upload | `uploading…` on the row, progress in a toast |
| Photo too large | `a file over the limit is not attached`, nothing uploaded |
| Upload failed | Toast, previous photo restored |
| Remove photo | Confirm: `remove your profile photo? contacts will see initials.` |

**Keys.** `e` edit the selected field, `c` change photo (file browser, images only, square crop preview), `Delete` remove photo (confirm), `Enter` save, `Esc` cancel.

**Data.** `profile_get`, `profile_set{field: pushname|about|photo}`, `ProfileChanged`.

### 10.24 Privacy

**Purpose.** Read and write the account's privacy settings. Writable in this build; the session supports it.

**Regions.** The Privacy section, one row per setting with its current value on the right.

```
┌ Privacy ────────────────────────────────────────────────────┐
│   last seen            everyone                    change   │
│   profile photo        contacts                    change   │
│   about                everyone                    change   │
│   status               contacts                    change   │
│   read receipts        on                          toggle   │
│   group add            contacts                    change   │
│                                                             │
│ read receipts off also stops you seeing other people's.     │
└─────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Loading | `loading privacy…` |
| Unsupported value | The value prints as the raw enum, never blank |
| Changing | Menu of allowed values for that setting, `Enter` applies |
| Applied | Row updates in place, toast `last seen: contacts` |
| Refused | Toast with the reason, value reverts |
| Read receipts off | The consequence line appears under the rows, in `dim` |

**Keys.** `Enter` open the value menu, `↑↓` moves the cursor, `Space` toggles read receipts, `Esc` back.

**Data.** `privacy_get`, `privacy_set{field, value}`, `PrivacyChanged`.

**Gaps.** None, if the sidecar exposes the writes. If a specific field turns out not to be settable, that row becomes `read-only` and says so; the screen does not lie about which ones.

### 10.25 Labels

**Decided for the mount.** Four calls, so the build does not reopen them:

- Filter carries the label as Filter::Label(id, name) beside All, Unread
  and Groups. The id and the name travel together, so nothing looks the name
  up again to draw it, and Filter stops being Copy - it is owned now.
- The pill row stays the three fixed pills, and a fourth pill carrying the
  label's name is drawn only while that filter is in force. The row never
  becomes a variable-length list of every label.
- That same name is drawn on one line above the list while the filter is on, as
  the screen section below asks. One source, drawn twice, so a pill and a header
  cannot disagree.
- labels.rs gets the three methods its footer already advertises: 
 new,
   rename, d delete, through label_create, label_rename and
  label_delete. A footer must not advertise a key that does nothing.
**Purpose.** WhatsApp labels: create, rename, recolour, delete, apply.

**Status: the chooser card is mounted, from the main menu, and 
,  and d work. Not the screen below.** `labels.rs` draws a centred card titled `labels` with the line `filter the list by label`, one row per label, `↑↓ choose · enter filters · esc closes` and `n new · r rename · d delete`. There is no colour swatch, no chat count, no two-pane layout, and no `c` key; the screen described next is the plan.

**Regions.** Full screen: label list left, 24 columns, colour swatch and chat count per row; the chats carrying the selected label on the right.

**States.** No labels (`no labels yet` / `n to create one`, plus a note that WhatsApp may refuse labels on a non-business account), empty label (`no chats with this label`), create failed (`whatsapp refused the label`), rename failed, delete confirm (`deleting a label doesn't delete the chats`), apply failed (toast, the chat's row reverts).

**Keys.** As built: `n` new, `r` rename, `d` delete (confirm), `Enter` filters the chat list by the label, `↑↓` moves, `Esc` closes. The plan adds `c` colour from a palette of 20.

**Data.** `label_create`, `label_rename`, `label_delete`, `label_add`, `label_remove`, `labels`.

### 10.26 Starred and archived

**Starred.** A view, not a screen: `Ctrl-K` then `starred`, or the `+` chip in the chat list. Messages starred on this device, newest first, grouped by chat, each row opening its chat at that message. Empty: `nothing starred yet`. Subtitle states the scope: `starred on this device` when the session does not expose a readable star flag, nothing when it does.

**Archived.** A filter in the chat list (`+` chip, or `a` to archive the selected chat). Archived chats are hidden from All, shown under Archived, and unarchiving returns them. This is real app state, shared with the phone.

### 10.27 Diagnostics

**Built.** diagnostics.rs, from the main menu: daemon_status and storage_info fill it, and a field the daemon has not answered reads as unknown rather than as a zero.

**Status: built, and not the screen this section describes.** `diagnostics.rs` draws a card titled `diagnostics` with three rows - `daemon`, `storage`, `clear` - each `asking…` until it answers, `not answered yet` when it stays unanswered, and `version unknown` rather than a made-up version; `clear` says `x clears the downloaded files, after a second press`. There is no metrics graph and no per-chat inspector; those are the plan half.

`Ctrl-L`. One card, read-only, for when something is wrong. Its rows are `daemon` (is it up, what does it say), `storage` (what the store and the downloads cost) and `clear` (which needs a second press). The sections this paragraph used to list - session, backend, counters - are the plan.

**Data.** `metrics`, the backend's own counters, the UI's counters.

### 10.28 Keyboard help

`?`. An overlay listing every binding for the current context, generated from the same table the dispatcher uses, so it cannot go stale. Two columns, grouped by context, current pane's group first. `Esc` closes.

### 10.29 New group (built)

`groupcreate.rs`. A card titled `new group` with two fields and nothing else: `name`, and `people`, where the numbers are typed separated by commas. Under the fields the card shows the count it read (`8 people`), and the key line is `tab next field · enter create · esc cancel`. A create is refused before it is sent with `a group needs a name and at least one person`, and the count is shown as `{count} people`. The bridge takes numbers rather than a contact picker, so this card asks for numbers: a contact picker here would be a promise the route cannot keep.

### 10.30 Composing a poll (built)

**Mounted where it types.** Ctrl-P in an open chat puts the composer in the box you
write in, one line at a time, and the box is one line tall while it is up: what is
typed is the poll, not the draft, and enter moves to the next step. The draft is
left alone and comes back when the poll is sent or cancelled.

`poll_compose.rs`. Three steps in one card, each with its own line: `poll to <chat> · question: … · enter goes to the answers, esc cancels`, then the answers, then `poll to <chat> · how many may one person pick? 1 or 2, enter keeps <n>`. Answers are added one per line; `with <n> answers, <m> each · enter sends it, esc goes back` says what is about to be sent. An answer over 100 characters is refused with the number in the line rather than by the server.

### 10.31 IPC surface (built, not a screen)

`ipc.rs`. The daemon and the client talk over a named pipe (`\\.\pipe\joney`): a request carries a name and its arguments, and the answers are the protocol's own replies. The client asks for `load chats`, `load messages`, `load older messages`, `mark read`, `send a file`, `load that chat`, `check the daemon`, `do that`. Nothing here is drawn: it is the wire under every screen, and a failure in it reaches the footer as one line.

### 10.32 Blocked numbers (built)

`blocked.rs`. A card listing the numbers this account has blocked, `u unblock · esc close`, `press u again to unblock <number>` for the second press that commits, `nobody is blocked` when the list is empty, and `asking the server…` while it loads. Blocking a chat is `b` in the chat list, which asks for a second press (`press b again to block this chat`).

### 10.33 Disappearing messages (built)

`disappearing.rs`. A card of the four timers — off, `24 hours`, `7 days`, `90 days` — with `↑↓ choose · enter sets it · esc close` and `press enter again to set <label>` before it commits. A one-to-one chat's timer is not readable from a linked device, so the card says `a linked device is not told a 1:1 chat's timer` rather than showing a value it does not have, and `we have not asked` before the first read.

### 10.34 Forwarding (built)

**Several chats at once.** The daemon takes a list -
`forward{chat_jid, message_id, to_jid[]}` - and the picker uses it: `space`
marks the row under the cursor, the row's detail slot says `marked`, the box's
border carries the count (`forward to Â· 2 marked`) so the number is read before
`enter` commits, and `enter` sends to the marked set - or to the row under the
cursor when nothing is marked. `space` again takes a mark off.
`forward.rs`. A picker over the chats, titled `forward to`, with `forward “<text>”` naming what is being sent, `enter forwards · esc cancels`, and `there are no chats to forward to yet` when the list is empty. A forward goes through the daemon's own client, not the bridge's forward route, because the bridge's route carries no text.

### 10.35 Jump to a date (built)

`jump.rs`. A one-line prompt, `jump to a date`, taking `year-month-day`; `a date looks like 2026-12-24` for a malformed one, `that date does not exist in this timezone` for a day that is not there, and `enter jump · esc cancel`. The thread then lands on the last message of that day, or says `that day has no end` when the day has nothing to land on.

### 10.36 Built and mounted, as of 31 December

Every screen here is opened by a key or a menu row, draws only what the daemon
actually answers, and has a test that drives it through the real key handler.
All of it was written after the last green gate on 30 December and none of it had
been compiled until the 04:20 gate on the 31st.

| Screen | Where it opens | File |
|---|---|---|
| Starred messages | main menu | starred.rs |
| Blocked numbers | Ctrl-X, main menu | locked.rs |
| Disappearing timer | a chat's menu | disappearing.rs |
| Forward to several chats | message menu, space marks a row | popup.rs |
| Labels and the label filter | main menu, then 
//d | labels.rs |
| Composing a poll | Ctrl-P in a chat | poll_compose.rs |
| Message info | message menu, on what you sent | info.rs |
| Settings | main menu | settings.rs |
| Diagnostics | main menu | diagnostics.rs |
| Channels, and one channel's card | main menu, then a channel's menu | channel.rs |
| Contact info | a direct chat's menu | contact.rs |
| Posting a status | main menu, "Post a status" | status.rs |
| Labels on a chat | a chat's menu, "Labels" | popup.rs |
| Search every chat | Ctrl-F with no chat open | popup.rs |
| New group | main menu, "New group" | groupcreate.rs |
| A channel's posts | Enter on a channel card | channel.rs |
| Typing and recording, sent | the composer, as it is typed in | app.rs |
| Join a group | main menu, "Join a group" | popup.rs |
| Accounts | main menu, "Accounts" | accounts.rs |
| Business profile | a direct chat's menu, on the contact card | contact.rs |
| Member export | the group card, `e` | app.rs |
| A new invite link | the group card, `I` | group.rs |
| Who sees a status | the status screen, as it opens | status.rs |

**How to find the next dead answer.** Every command the daemon answers with data
needs a reply arm, and the reply match ends in `_ => {}`, which swallows the ones
that are missing without a word. The sweep is two greps: the commands the daemon
answers with `Reply::ok` and a payload, against the `"tag" =>` arms in `app.rs`.
It found four on the night of 31 December; the ones that answer `ok_empty` need
no arm, because what changed arrives as an event.

**The cards take their colours from the theme.** They were written against a
crate::ui::palette that no longer exists; every colour on them now comes from
the Skin the frame is drawn with, through ui::card for the box and &Skin for
everything inside it. A change of theme reaches every card, which is the reason
the old palette was not kept as a compatibility layer.

**What each screen looks like.** cargo run --example frames -p joney-tui draws
every card below into a plain buffer with a fixture app - no daemon, no session -
and prints each frame with its size. The frames are how a layout change is judged
without a live account, and they are what the twelve screenshots in the last
review were shot from.
**What each card's frame must show.** The size is the room the card was drawn in;
the card is centred in it, so the frame also shows how it sits over the chat list
behind. Every one of these was shot on 31 December and read line by line.

| Card | Frame | What the frame must show |
|---|---|---|
| Starred | 100x26 | the count in the border, then each hit as chat name and message, `[photo]` where a picture came with no caption, and the key line |
| Blocked | 100x24 | the numbers as `+91 90000 00018`, never a wire address, and `u unblock · esc close` |
| Disappearing | 100x24 | the chat's name in the title, off, 24 hours, 7 days and 90 days, with the current one marked `now` |
| Labels | 100x24 | `filter the list by label`, all chats, then each label with a dot in its own colour, and `n new · r rename · d delete` |
| Message info | 100x26 | sender and time, the receipt word, starred and edited, a rule, then the message itself |
| Settings | 100x28 | the account's number as `+91 98765 43210`, name, about, devices, a rule, the six privacy rows, and two key lines that fit 52 columns |
| Diagnostics | 100x26 | the daemon's version and socket, the session, messages and chats stored, events since start, database and media sizes, the clear key |
| Channels | 100x24 | each channel with its follower count, and the key line |
| A channel's card | 100x26 | followers, a rule, the description, `enter load the last posts`, `f follow · u unfollow · m mute`, and the invite code the daemon gave |
| Contact info | 100x24 | name, the number in the same shape as settings, a rule, then `m message · b block`, `y copy · x clear · l labels`, `esc closes`, each of which fits 34 columns |
| Posting a status | 100x24 | where a status goes, what has been typed, `enter post · esc cancel`, `ctrl-a attach a photo or a video` |
| Composing a poll | 100x24 | the composer line reading `poll to Rachael · answer 1: yes · enter adds…`, drawn in the composer rather than in a card of its own |
| Forward, two marked | 100x26 | `Forward to · 2 marked` in the title, a search row, each chosen chat marked, and `↑↓ choose  Enter do it   Esc close` |

The fixtures behind these frames live in `crates/joney-tui/src/shots.rs`, so the
example and `tests/skin.rs` shoot the same screens: the test fails if a card draws
a colour that is not in the skin, and fails if a card stops being painted at all.
The example prints text only, so a frame proves layout, borders, glyphs and
wrapping; the inks are proved by the test, which reads the styles in the buffer.

**The declarations that were missing.** Thirteen modules the tree referenced were
declared nowhere in `lib.rs`: `blocked`, `channel`, `diagnostics`, `disappearing`,
`group`, `groupcreate`, `info`, `labels`, `overlay`, `poll_compose`, `settings`,
`starred` and `tile`. Nothing that used them could compile before they were
declared on 31 December, which is why the first commit of that night adds thirteen
lines to `lib.rs` and nothing else.

Three modules were written and referenced by nothing at all, and were deleted:
`actions`, `forward` and `pairing`, 1412 lines between them, each proved
unreferenced by grep before it went. `overlay.rs` lost the half nothing drew and
kept the wrap that three cards call.

Six files were neither declared nor deleted, which a second look showed was
a list of the files declared with `pub mod` only: `pace` and `qr` were declared
privately and are in use. Of the six, `react`, `picker` and `search` repeated work
the tree already does - reactions through `Act::React` and `Event::ReactionChanged`,
attachments through `Popup::attach`, in-chat search through `search_in_chat` - and
were deleted. `jump` and `poll` had no equivalent in the tree and were written against the
`ui::palette` the port deleted. Both are ported to the skin now, WIP and undeclared
until they are gated and mounted. `index` is deleted. The thread has no line index:
it is drawn straight from `lay`, nothing has measured it slow, and a cache for a
problem that cannot be shown is how the last refactor rotted. If a long page is
ever measured slow, the index gets rebuilt on `lay` then, with the measurement
attached.

---

## 11. Build order

Four tiers. Tier 0 is the shortest path to a client that can be used for real messages, not a demo. Do not start a tier before the one below is finished and render-verified, because every later screen borrows the frame, the state vocabulary and the keymap from it.

### Tier 0: a client he can actually use

1. Frame and panes (section 5), palette (4.2), glyphs (4.3), footer and toast (6).
2. Connect and pair: 10.1, 10.2 with QR and pairing code.
3. Chat list: 10.4 with All only, times, previews, sorting.
4. Conversation: 10.5 with text, date dividers, grouping, own-message ticks, scroll and `PageUp` older.
5. Composer: 10.7 with plain text, `Enter` send, `Alt-Enter` newline, optimistic send and reconcile.
6. Live updates: `MessageNew`, `Receipt`, `AccountState`, plus the offline and reconnecting line in the footer.
7. Media, read-only: images as half-block tiles, documents as metadata rows, download on `Enter`.

Done when: pair a real account, read a real conversation, send a real message, watch a reply arrive without touching anything, and the budgets in section 9 hold at 140x40.

### Tier 1: it stops feeling like a viewer

1. Unread, archive, pin, mute, all from app state, with mark read and unread.
2. Message actions: reply, react, edit, revoke, delete, copy, star (10.12).
3. Attachments out: image, document, video, with captions (10.9).
4. Search: the local index (10.6) and jump to date.
5. Message info, toasts and confirmations completed.
6. Contact info (10.14) with avatars.

Done when: a whole day of real use needs no other client for text, images and documents.

### Tier 2: the rest of the composer and the social surfaces

1. Emoji, sticker and GIF pickers (10.8).
2. Voice notes: record, send, play, played receipt (10.10).
3. Polls: compose, vote, results (10.13).
4. Forwarding, multi-select, labels (10.25).
5. Group info and the admin panel (10.15, 10.16), communities read-only (10.17).
6. Channels: list, thread, info, directory (10.18) and channel creation (10.19).
7. Settings: profile and photo (10.23), privacy (10.24), notifications, appearance, storage, accounts (10.22).
8. Global search over the index (10.6).
9. Starred view (10.26).

Done when: nothing in the tier-2 list is missing from a week of real use.

### Tier 3: the long tail

1. Status posting and deleting (10.20).
2. Diagnostics (10.27) and keyboard help generated from the dispatcher (10.28).
3. Multi-account switching (10.3).
4. Calls, as the declared surface in 10.21, wired to the real media path only if it is ever built.
5. Scheduled sends, if they turn out to be wanted.
6. Accessibility pass: an ascii glyph set, a light palette, and a contrast check at 4.5:1 for every colour pair.

### How each screen is verified

Every screen, state and overlay is **guilty until proven innocent**. A screen counts as done only when it has been rendered and looked at, at 140x40, 100x30 and 180x50, in each of its states, including the hard ones (offline, empty, no results, error, permission denied). A state that has never been drawn is not implemented, and a commit that adds one says which states were rendered.

---

## 12. Appendix

### 12.1 Where each entity field comes from

| Entity field | Source |
|---|---|
| `Chat.jid`, `name`, `last_message_at`, `archived`, `ephemeral_secs`, `labels`, `unread`, `pinned`, `muted_until` | session app-state sync, normalised by the backend |
| `Chat.preview`, `preview_kind` | the backend's own message store, last message per chat |
| `Chat.unread_count` | backend count of incoming messages past the read watermark |
| `Chat.draft`, `last_read_at` | local |
| `Message.*` | session events and history sync, stored by the backend |
| `Message.ack` | receipt events (`delivered`, `read`, `played`) |
| `Message.edited_at` | edit events |
| `Message.forwarded`, `view_once`, `expires_at`, `poll`, `location`, `contacts` | session message metadata |
| `Media.*` | session metadata plus the backend's download cache |
| `GroupDetail.*` | group info query plus participant query |
| `ChannelInfo.*` | channel info query, `muted` and `following` from app state |
| `CommunityInfo.*` | parent group info plus child group list |
| `PrivacySettings.*` | privacy query, written back through `privacy_set` |
| `Profile.*` | own profile query |
| `StatusPost.*` | status send and delete results, kept locally |

### 12.2 Open questions for whoever builds the backend

These do not block the UI, but the UI assumes an answer:

1. Does app-state sync give us pinned, muted and unread per chat reliably on a fresh pairing, or only after the phone pushes it? The UI shows a dot instead of a count when the count is not yet known, and the sort falls back to `last_message_at` alone when pinned state is empty.
2. Does the sidecar surface a readable star flag, or do we keep stars local? The starred view's subtitle changes with the answer, and nothing else does.
3. On reconnect, how much is refetched: the whole chat list, or a delta? The UI assumes the whole list plus the open chat's last page.
4. Are receipt events reliable enough on a flaky link to drive ticks, or should the backend also reconcile own-message state after a reconnect?
5. Does the local search index cover history the user has never opened? If it does not, the search overlay must state its scope in messages indexed, not in chats searched.

### 12.3 Deliberately out of scope for v1

- Video playback inside the terminal.
- Map tiles for locations.
- WhatsApp's GIF search (a client-side provider, not part of the protocol) and the sticker pack directory. Both are replaced by libraries built from what the account already has, and both say so on screen.
- Viewing other people's statuses (3.2).
- Reacting to channel posts (3.2).
- Creating or administering communities (3.2).
- Group voice and video calls, and community calls.
- Message translation, AI features, or anything that reads messages with a model.
- Themes beyond one dark palette and one light palette.
- Mouse support beyond the scroll wheel, if that turns out to be free.

### 12.4 One page summary, for the impatient

Two panes: the chat list and the thread, over the theme's wallpaper, with a one-row footer and a card for everything else. One accent, no gradients, no emoji in chrome, 12-hour clock. One overlay at a time, one announcement per cause in a toast, one banner for connection state, three toasts maximum. Keys are letters in lists and `Ctrl`-modified for anything global; `Esc` always goes back and `q` quits. Only what is on screen is rendered, decoded or fetched; media decodes at display size and is culled when it scrolls away; history loads only when asked for. Group admin, channels including creation, polls, profile and photo, privacy writes, presence and labels are all achievable and all specced. Where a linked device genuinely cannot do something, which is a short list in 3.2, the screen says so in one line instead of faking it.


## Missing on the daemon

- **Communities.** community_info is answered with Unsupported and the
  reason is in the daemon: communities are declared read-only by nature (spec
  3.2) and reading them is not built. There is no client-side guess for a
  community screen until the daemon can send one, so no key advertises it.
- **Calls.** Every call command is refused by the daemon with its own reason, so
  the contact card does not advertise c and the chat menu offers no call.
- **Searching all channels.** `channel_directory` answers only `view: subscribed`,
  which is the list this account already follows. Every other view is refused
  with the reason that searching all channels needs the directory cursor, and
  `query` is ignored. So the channel card offers no search line and no view
  chips, and a channel this account does not follow cannot be found from the
  client until the daemon can answer that question.
- **Other people's statuses.** status_list is refused on a linked device with
  the daemon's own reason, so the status screen posts and never draws a list of
  other people's posts.
- **A status's audience.** The composer says nothing about who will see a post.
  The audience is the phone's status privacy, which this client reads on the
  settings card and does not set; a guess there would be a privacy claim.Keys are only advertised when the daemon can answer them. What the interface
used to offer and cannot:

- **A group's photo.** The group card advertised `P photo` and nothing happened.
  No command carries a picture for a group. The key is gone from the card's
  footer until the daemon can take one - something like
  `GroupSetPhoto { jid: String, path: String }`, or `GroupSet` with
  `GroupField::Photo` carrying a path the daemon can read off this machine.
## Decided, not yet done

- **One of the two forward pickers goes.** `forward.rs` is the one 10.34
  describes; the key opens `Popup::forward` in popup.rs, which does the same
  job over the same chat list. A duplicate, not a missing screen.
- **actions.rs goes.** The message menu that is drawn lives in popup.rs; actions.rs
  holds a second, unmounted copy of the same list (Action::Played, Retry, Reply,
  Star, Forward, Copy, Info, React, Download, Vote, Jump, Edit, Delete, Revoke)
  with its own keys and sentences, and nothing calls it. Delete the module rather
  than mount it, so there is one menu.
- **overlay.rs keeps only `wrap`.** The Overlay type and its unlink confirm have no
  caller; unlinking goes through `Popup::confirm`. Delete the dead half, keep the
  helper the channel, status and group-create cards use.

Both wait until the branch compiles at the 04:00 gate and is pushed.