# Joney - terminal WhatsApp client: UI specification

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
  owned                bool     created by this account (no wire source, 10.18)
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
label_create{name, color}  label_rename{label_id, name, color}  label_delete{label_id}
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
channel_info{channel_id}  channel_create{name, description?}  channel_update{channel_id, name?, description?}
channel_follow{channel_id, on}  channel_mute{channel_id, on}
channel_messages{channel_id, before?, count?}   channel_directory{view?, query?, cursor?}
profile_get{}  profile_set{field, value}   field: pushname|about|photo
privacy_get{}  privacy_set{field, value}
call_start{jid}  call_answer{call_id}  call_reject{call_id}  call_hangup{call_id}  call_state{}
account_login_qr{device_id}  account_login_code{device_id, phone}
account_logout{device_id}  account_reconnect{device_id}  account_list{}
device_get{device_id}  device_remove{device_id}
device_passkey{device_id}  device_passkey_response{device_id, assertion}  device_passkey_confirm{device_id}
device_webhook{device_id}  device_webhook_patch{device_id, patch}
device_proxy{device_id}  device_proxy_set{device_id, proxy_url}  device_proxy_check{device_id, proxy_url?}
diagnostics{}  daemon_status{}  hello{protocol}  storage_info{what}  clear_cache{what}
```

**Added after the first draft of this spec.** These are in the daemon and answer today; a screen that
was written against the block above alone would not know they exist. §10.29 to §10.33 cover what each
one shows.

```
send_link{chat_jid, url, caption}  send_contact{chat_jid, name, phone?}  send_location{chat_jid, latitude, longitude, name?, address?}
schedule_send{chat_jid, text, at, timezone}  schedules_list{status?}  schedule_change{schedule_id, action: pause|resume|cancel}
chats_list{archived}  chat_get{chat_jid}  load_around{chat_jid, ts, limit}  message_info{chat_jid, message_id}
message_pin{chat_jid, message_id, on}  starred_list{limit}
search_all{query, chats}  search_in_chat{chat_jid, query, limit}
chat_clear{chat_jid}  chat_delete{chat_jid}  draft_set{chat_jid, text}
groups_list{}  group_create{name, participants[]}  group_photo{jid, path}
group_export{jid}  group_info_from_link{link}
newsletters_list{}
channel_live_updates{}  channel_subscribe_live_updates{channel_id}  channel_unsubscribe_live_updates{channel_id}
channel_message_updates{channel_id, after, count?}  channel_download{channel_id, server_id}
block{jid, on}  blocklist_list{}  contact_check{phone}  business_profile{jid}  presence_set{available}
profile_photo_remove{}  labels_list{}  status_list{}  status_privacy{}  diagnostics{}
community_link{parent, child}  community_unlink{parent, child}
```

Four of these answer `Unsupported` on purpose and the reply says why: `community_link`,
`community_unlink` (the bridge only reports whether a group belongs to a community), `privacy_set`
(settings are changed on the phone) and the `call_*` family (the bridge serves `/call/*` only when
built with VoIP). A screen should hide them rather than offer a button that always fails.

### 2.3 Rules the backend owes the UI

- **One event stream, deduplicated.** WhatsApp can deliver the same event twice. The backend drops duplicates by `(event, id, timestamp)`.
- **Never block the UI.** Every command returns within 50 ms with "accepted" or an error. Slow work reports through events.
- **Local store first.** `load_messages` serves from disk instantly and reports `Backlog` when it has fetched more. The UI never waits on the network to draw a chat it has seen before.
- **Own sends are not echoed.** A sent message is inserted locally at once and reconciled on `SendResult`.
- **A refusal says what happened.** Every error from the bridge carries a `code` as well as an HTTP status, and the status alone is ambiguous: 409 is a taken device slot, an unlinked account or a call in the wrong state, and 429 is joney's own pacing or WhatsApp refusing the account outright. The backend reads the pair and answers with the meaning, so the UI shows the sentence it is handed instead of composing one from a status number. A status is a category; the code is the meaning.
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
| **Reacting to channel posts** | Channel messages live outside normal chat storage, and the reaction path is keyed by a chat message id. Reaction **counts** on channel posts are readable and are shown. Sending a reaction is not. | Channel posts show their reaction counts. `e` on a channel post says `reactions on channels can't be sent from a linked device` in the status bar and does nothing else. |
| **Listing or administering a community** | `community_info` answers `unsupported`: the bridge says whether a group belongs to a community and cannot list one or change it. So there is no way to enumerate a community's parent and sub-groups, and creation and admin are out too. | A group that belongs to a community says so from its own `group_info` (`linked_parent_jid`), and its announcement group opens as a chat. 10.17 shows that one link and says the sub-group list cannot be read, instead of drawing a tree it cannot fill. |
| **WhatsApp's own linked-devices list** | The list of devices linked to the phone is a phone-side view; there is no query for it. | Settings shows Joney's own accounts instead, titled "Accounts", with a line saying they are not the phone's linked devices. |
| **A second account, and Web's account switcher** | WhatsApp Web switches between accounts; a linked device holds one. The bridge serves many slots, but Joney's daemon holds one session host and pairing acts on that session, not on the slot id. | Settings → Devices lists and administers the slots the bridge already has - webhook, proxy, passkey, remove - and pairs the one session. No command creates a slot, because one would have nothing able to pair it. A second account needs a session host per slot, which is a daemon change and not a route (12.2). |
| **Edit history beyond what we saw** | WhatsApp sends the new text only, never the previous versions. | Message info shows edits Joney observed while running. Earlier ones are simply absent, with no placeholder. |
| **Who viewed your status, view counts** | Not delivered to linked devices. | Nothing. Own posts show no view count at all rather than `0 views`. |
| **Group voice and video calls, community calls** | Only 1:1 calls have a protocol path worth having. | Calls are declared and visibly unsupported (10.21). |
| **Writing privacy settings** | The bridge reads `GET /user/my/privacy` and has no route that writes any of it. | The privacy screen is read-only and says the change is made on the phone (10.24). |

### 3.3 Available, and therefore required

Every one of these is achievable and is expected to be built. A screen that omits one of them is incomplete, not scoped.

| Surface | Notes for the backend |
|---|---|
| **Group admin, in full** | Create, add (with `send_invite` fallback), remove, promote, demote, join requests approve and reject, invite link get and revoke, name, topic, photo set, locked, announce, member add mode, join approval, disappearing timer, leave, export participants. |
| **Channels** | Directory with views and categories and cursor paging, follow, unfollow, mute, unmute, read posts, media download, counters (views, forwards, reactions). **Create a channel.** Editing one is not: `channel_update` answers `unsupported`, because the bridge can start a channel and cannot change one, so a name or description is changed on the phone (10.19). This row said both until the handler was read, and it is the same shape as the privacy row below - a promise list is where a wrong word costs a whole screen. |
| **Polls** | Create with question, options and max answers; vote and withdraw; results with counts. |
| **Profile** | Push name, about, profile photo upload and removal. |
| **Privacy** | Read last seen, profile photo, status, read receipts and group add, and show them. The **write** is not available: the bridge has no route that writes any of it, so `privacy_set` answers `unsupported` and the change is made on the phone (10.24). This row used to say "read and write", and that one word is where the whole writable-privacy screen came from. |
| **Presence and typing** | Subscribe per contact; receive and send typing. The notification caveat in 10.22 still applies and is still shown: turning presence on stops the phone getting push notifications. |
| **Calls** | Declared, not built: start, answer, hangup **and decline** all answer `unsupported` until the media path lands. So 10.21 draws the band from the `call_offer` push and its one key clears the band on this screen without telling the phone; the log is read from stored rows. This row used to say it declines with `call_reject`, which the handler refuses, so the band promised an action that returns an error. |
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
| **Offline** (backend unreachable) | Banner, persistent | `offline · retrying in 4s · Ctrl-R now` | Cached content stays readable; the composer accepts text and queues it |
| **Reconnecting** | Same banner, different text | `reconnecting · attempt 3 · next in 8s` | Same as offline |
| **Logged out** | Banner, `danger` | `this account was logged out on the phone · Ctrl-L to pair again` | Everything cached stays visible, greyed |
| **Permission denied** | Inside the dialog that asked, plus a toast | `only admins can add members here` | The dialog stays open with the control disabled and the reason under it |
| **Refused by WhatsApp**, not by joney | Status bar right slot in `danger`, and a toast | `WhatsApp is not accepting sends from this account right now. That is their limit, not joney's.` | Nothing in the panes changes; the composer keeps the text so it can be sent somewhere else |
| **Rate limited / pacing** | Status bar right slot, and on the composer's own row | `pacing · 2 queued · next in 6s` | Messages already sent show their tick state; queued ones show `queued` |

### 6.2 Rules

1. **One announcement per cause.** If three chats fail to load, the status bar says `couldn't load 3 chats` once, not three toasts.
2. **Announcements expire or clear on success.** Nothing stays in the status bar after the thing it described succeeded.
3. **Spinners are expensive and rarely worth it.** A progress indicator is text plus an 8-frame glyph cycle, advanced only while something is genuinely in flight, at 12 frames per second, drawn in the status bar only. No spinner ever appears inside a list or a bubble.
4. **Errors keep the data.** A failed refresh never empties a pane that had content.
5. **The toast stack is three deep, one line each, four seconds,** bottom-right of the list pane, `raised` background. Destructive confirmations never use toasts; they use dialogs.

### 6.3 The wire codes, and the state each one becomes

Every refusal carries a `code` and a `message`. The `code` picks the state from 6.1; the `message` is the sentence under it, printed whole, because it is the only text that knows what actually failed. Never branch on the HTTP status or on the message: the status is a category and the code is the meaning.

| `code` | What it means | Retrying can help | The state it becomes (6.1) | The line the interface shows |
|---|---|---|---|---|
| `bad_request` | The daemon refused the request itself: a field missing, an id that is not an id, a body over the limit. The interface sent something wrong. | No, and it is a bug in the interface | Error, logged with the command name | `the interface asked for something impossible · {message}` |
| `unsupported` | The daemon knows the command and has not built it yet. | No | Error once, then the control is disabled | `not built yet · {message}` |
| `not_found` | The thing is gone: the chat, the message, the device slot, the label. | No | Error, and that one row drops out rather than the list | `that is gone now · {message}` |
| `bridge_unavailable` | The bridge process is not running, or not listening where it should be. | Yes, and it is the banner rather than an error | Offline | `offline · retrying in 4s · Ctrl-R now` |
| `bridge_error` | The bridge answered, and the answer was a refusal: WhatsApp said no, or the shape did not parse. | Only if the message itself names pacing or a retry | Refused by WhatsApp, or Error | `{message}`, the bridge's own sentence, never paraphrased |
| `not_paired` | The account needs pairing, or was logged out on the phone. | Only after a scan | Logged out | `this account was logged out on the phone · Ctrl-L to pair again` |
| `rate_limited` | WhatsApp's own send pacing. The daemon does not wait: the send has already returned. | Later, not now | Rate limited / pacing | `pacing · {message}` |
| `store` | The local database failed. | Once; a second failure in a row is not transient | Error, and the pane keeps what it had | `couldn't save · {message}` |
| `io` | A file could not be read or written: an attachment, an avatar, an export. | Once | Error on the row that needed it, not on the pane | `couldn't open that file · {message}` |
| `timeout` | The bridge was there and WhatsApp did not answer in time. A different thing from unreachable, and it sends the user to a different place. | Yes | Error, retryable with Ctrl-R | `no answer in time · Ctrl-R to retry` |
| `wrong_chat_kind` | The command does not apply to this kind of chat: a poll in a channel, a member list in a direct chat. | No | Not an error: the control is disabled before it is asked | `not available in this chat` |

Three of these are not toasts and must never be shown as one: `bridge_unavailable` is the banner, `not_paired` is the banner with the pair key, and `rate_limited` belongs on the composer's own row. A toast for any of the three tells the user to fix something that is already being handled.

The `message` is the daemon's, not the interface's: a bridge sentence (`the bridge answered 500: ...`), a store sentence, or a path. Print it after the interface's own clause, in `dim`. Do not reword it.

`wrong_chat_kind` should never arrive: the screen knows the chat's kind and disables the control before it is asked (section 10.5). If it does arrive, a screen read the kind wrong, and the toast is the evidence.

### 6.4 The five pushes a first draft forgets

Five of the twenty-seven pushes are not a message arriving, and each one moves something the user may be looking at. A client that ignores them is not broken, it is stale, which is worse: it shows a poll with last night's counts and a banner that says connected.

| Push | When it arrives | What it changes | What to do if the thing is not on screen |
|---|---|---|---|
| `queue_depth` | Whenever the number of sends waiting on the transport changes, including to zero | The status bar's right slot: `2 queued` when it is not zero, nothing at zero | Nothing. It is global. |
| `bridge_state` | The bridge connects, drops, retries, or comes back | The banner, in the words of `detail` when it carries one (`retrying in 4s`) | Nothing: the banner is global. Do not compose your own sentence when `detail` is there. |
| `poll_changed` | Someone votes, or a poll is closed | The poll block inside that message, in place: counts, and the winning option | Nothing. A poll is only ever drawn inside its message, and it is refetched with the message. |
| `newsletter_update` | A channel is followed, unfollowed, muted, or renamed | That channel's row, and the channel screen's header | Nothing if the list is closed; the row is refetched when it opens. |
| `call_offer` | An incoming call starts | The call overlay (section 10.21), from `call_id`, the caller, and `group_jid` when it is set | Draw it anyway. A call the user cannot see is a call they miss. |

`queue_depth` is the only honest source for "is anything waiting": do not count sends in the interface, because the transport's queue is not the interface's, and a send that is queued here and dropped there would never leave the status bar.

### 6.5 The pushes, and what each one redraws

Every push lands somewhere specific. None of them causes a reload: each says what changed, and the screen that shows that thing redraws that thing. A push for something that is not on screen updates the store and draws nothing.

| Push | Lands in | What changes |
|---|---|---|
| `message_new {message}` | the thread, if that chat is open; the chat list, always | a row at the bottom of the thread and the row's preview, time and unread count in the list. If the chat is not open, the list is the only thing that moves. |
| `message_edit {id, chat_jid, text, edited_at}` | the thread | that row's body, in place, with `edited` in `dim` after the time |
| `message_revoked {id, chat_jid}` | the thread | the row becomes `this message was deleted` in `dim`; the body is gone from the store as well |
| `message_deleted {id, chat_jid}` | the thread | the row leaves, with no placeholder: this was deleted for this device only |
| `reaction_changed {message_id, chat_jid, reactions}` | the thread | the reaction strip under that message, replaced rather than merged: the push carries the whole set |
| `poll_changed {message_id, chat_jid, poll}` | the thread | the poll block inside that message: counts, the winning option, and whether it is closed |
| `receipt {message_ids, chat_jid, kind, from_jid}` | the thread, and the list's preview tick | the tick on those rows only. A receipt for a chat that is not open updates the store and draws nothing. |
| `chat_upsert {chat}` | the chat list | that row, inserted or replaced; a chat that is new to the list also moves the rail's unread count |
| `chat_removed {jid}` | the chat list | the row leaves. If it was the open chat, the thread closes and the list takes focus. |
| `chat_flag_changed {jid, archived?, pinned?, muted?}` | the chat list | the row's position and its flag glyphs. A field that is absent means unchanged, so only what is present is applied. |
| `presence {jid, state, last_seen?}` | the open thread's header, and contact info | `online`, or `last seen 9:41 pm`. Nobody else on screen changes. |
| `chat_presence {jid, state}` | the open thread's header | `typing…` or `recording…`, and back to the member count when the state says so |
| `group_participants_changed {group_jid, added, removed, promoted, demoted}` | group info, if open; the thread's header count | the member list and the count. The thread does not re-query. |
| `group_info_changed {group_jid, fields}` | group info, and the thread's header | only the fields named in `fields`: a name change does not redraw the photo |
| `label_changed {labels}` | the labels list, and every row's label chips | the whole set, replaced |
| `newsletter_update {jid, kind}` | the channels list, and that channel's header | followed, unfollowed or muted |
| `call_offer {call_id, from_jid, group_jid?}` | the call band | draws it. A second offer replaces the band rather than stacking: there is one call at a time. |
| `call_state {call_id, state}` | the call band | the band's words. A state for a call that is not showing is ignored. |
| `account_state {account}` | the accounts screen, the banner, and that row on the devices screen | linked, logged out, or needs pairing |
| `send_queued {client_id, chat_jid}` | the thread's optimistic row | the row's tick becomes `queued` |
| `send_result {client_id, ok, message_id?, error?}` | the thread's optimistic row | `✓` and the real id, or the row turns `danger`, keeps its text, and shows `error` under it |
| `media_progress {message_id, chat_jid, percent}` | that message's row, or the media viewer if it is open | the progress line, nowhere else |
| `media_ready {message_id, chat_jid, media}` | the same two places | the placeholder becomes the media; a voice note becomes playable |
| `backlog {chat_jid, count}` | the thread | `count older messages arrived · Ctrl-U to load` in the status bar. Nothing moves until the user asks. |
| `bridge_state {state, detail?}` | the banner | the banner's words, from `detail` when it is there |
| `queue_depth {depth}` | the status bar's right slot | `2 queued`, and nothing at zero |
| `notice {level, text}` | the status bar or a toast, by `level` | one line, once |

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
| **Call** | Full-width band at the top of the frame, not modal | `Ctrl-X` decline, `Esc` dismiss. No answer key: this build cannot make calls, and an answer button that fails after it is pressed is worse than none (10.21) |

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
3. **Pane and screen bindings.** The focused pane's table (8.3, 8.4, 8.5), or, on a full screen, the keys that screen's own section lists under **Keys.**
4. **Global bindings.** Section 8.2.

Two consequences worth writing down:

- No global binding is a bare printable character except `Esc`, `Tab`, and `?`. Everything else global is `Ctrl`-modified, so it can never collide with typing.
- There is **no letter type-ahead** in the chat list. bare letters are the list's own bindings (8.3), so a letter typed to jump would fire an action instead Jumping by name is `/` (filter) or `Ctrl-K` (quick switch), both of which are instant and local.

### 8.2 Global

| Key | Action | Notes |
|---|---|---|
| `Esc` | Back one level: close overlay, leave composer, cancel reply, close info, else collapse thread to list | Never quits |
| `Tab` / `Shift-Tab` | Next / previous pane | Skips panes that are hidden |
| `Ctrl-Q` | Quit Joney | Confirm only if a draft or an unsent queue exists |
| `Ctrl-K` | Quick switch: chats and contacts by name | Overlay, instant from local store |
| `Ctrl-B` | Schedule the composer's text for later | Opens the time field from 10.29; the composer keeps its text |
| `Ctrl-T` | Record a voice note | In the composer only; `Enter` sends, `Esc` cancels |
| `Ctrl-X` | Hide the incoming call band on this screen | The call band only; nothing is sent, because `call_reject` answers `unsupported` too (10.21) |
| `Ctrl-F` | Search in the current context | Thread: in-conversation. List: chat filter. Channels: channel search |
| `Ctrl-Shift-F` | Global message search | Section 10.6 |
| `Ctrl-N` | New chat by number | Prompt |
| `Ctrl-R` | Retry the last failed thing, or reconnect if offline | The one key that always recovers |
| `Ctrl-J` | Jump to date or message | Prompt |
| `Ctrl-L` | Diagnostics panel | Section 10.27 |
| `Ctrl-,` | Settings | Section 10.22 |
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

Filters are visible as a single row of chips at the top of the list, `accent` on the active one, with counts where the backend has them.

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
| `d` | Delete for everyone: your own message, or anyone's in a group you administer (confirm) |
| `D` | Delete for me (no confirm) |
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
| `Ctrl-P` | New poll: opens the poll dialog when the input is empty (10.13) |
| `Ctrl-O` | Attach: file browser |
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
- Thumbnails: only when the backend already has one. Never fetch a thumbnail to draw a list row.
- Video: never decoded. Show a poster frame if one exists, else a placeholder tile with duration and a `▶`. `o` opens the OS player.
- Stickers: first frame only. Animated stickers animate only while the cursor is on them, at 8 fps, one at a time.
- Voice and audio: playback is the backend's job, not the UI's. The UI draws the waveform from the cached amplitude array (32 bars, computed once by the backend) and a progress line.

**History.** Nothing is loaded until it is asked for.

- Opening a chat loads the newest 50 messages. `PageUp` at the top requests 50 more. There is no "load all", no prefetch of the next page, and no background sync of chats the user has not opened.
- Jump to date loads one page around the target and reports `loaded 50 messages around 12 Dec` in the status bar.
- The backend may hold more in its store than the UI has; the UI asks for a window and holds a window (cap: 5,000 messages, oldest dropped first).

**Chat list previews.** Fetched per visible row only, one request each, cached permanently, at most 4 in flight. A row that has never been visible has no preview and shows only its time. This is deliberate: it is 30 requests on a screen, not 300.

**Avatars.** Fetched per visible row only, cached on disk as a 32x32 RGB blob (3 KB), never as a full image. Group and channel art follows the same rule, and falls back to initials when it is missing or refused.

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

**Data.** `daemon_status` for the bridge's version and reachability, `diagnostics` for the bridge's own counters, and `account_list` for the slots: `device_id`, `display_name`, `jid`, `phone`, `is_business` and `state`. `state` is the one that matters here: `disconnected`, `logged_in` or `logged_out`, and it is a state rather than a pair of booleans, so the screen branches on it once instead of asking two questions that can disagree.

**When the daemon dies.** The interface starts the daemon, so it can also lose it. If the daemon exits after starting, this screen comes back with `can't reach the joney backend`, the address it tried, and the last line of the log under it, and `Ctrl-R` tries again. It does not freeze on the last frame it had: a screen that stops updating and says nothing is indistinguishable from an app that is working and has nothing to say.

**Gaps.** None. This screen is the honest face of everything the session cannot tell us.

### 10.2 Pairing and login

**Purpose.** Pair a new account or re-pair an existing one, by QR or by phone code.

**Regions.** Two columns at ≥ 96 columns wide, stacked below. Left: instructions, 40 columns. Right: the QR or the code.

```
┌ Pair this device ───────────────────────────────────────────┐
│ On your phone: WhatsApp → Settings → Linked devices →       │
│ Link a device, then scan this code.                         │
│                                                             │
│        █▀▀▀▀▀█ ▄▀▄ █▀▀▀▀▀█        code refreshes in 18s     │
│        █ ███ █ ▀▀▄ █ ███ █                                  │
│        █▄▄▄▄▄█ █▀█ █▄▄▄▄▄█        [ p ] pair with a code    │
│                                                             │
│  waiting for scan…  Esc cancel                              │
└─────────────────────────────────────────────────────────────┘
```

The code is drawn with half blocks, two modules to a cell, dark on white, with the quiet zone the
standard asks for, sized to the pane. The bridge sends it one of two ways: as a PNG, decoded once into
a module matrix, or - from a host that renders no images - as the raw pairing string, which is encoded
here. Both arrive as the same matrix, so the screen draws them identically and neither path is a
special case in the drawing code. It is re-fetched when its lifetime runs out, and the countdown is
shown.

**States.**

| State | Shows |
|---|---|
| Loading QR | `getting a code…` |
| QR ready | The code and a countdown |
| QR ready, sent as a string | The same code, encoded here from the pairing string because the host sent no image |
| Window too small to scan | No code drawn: `the code itself:` and the string under it, rather than a smudge a phone cannot read |
| QR expired | The code is cleared and the line says `That code expired, getting another.`; a fresh one is asked for at once |
| Expired, and nothing has come | After 15 s with no new code: `joney's helper has not sent another code yet. Use your phone number instead, or open joney again.` |
| Waiting for scan | `waiting for scan…` and the countdown |
| Pairing code ready | `ABCD-1234`, the phone number it is for, and `enter this on your phone` |
| Pairing accepted | `paired as +91 …` and a 1 s hold before moving on |
| Rejected / expired code | `that code expired · p for a new one` |
| No QR image | `the backend didn't return a QR image` plus the path it tried, and `p` for code pairing |

**Keys.** `p` pair with a phone number (prompt, digits with country code), `r` refresh, `Esc` cancel and return to the account list, `Ctrl-Q` quit.

**Data.** `account_login_qr {device_id}` answers the QR (as a PNG or as the pairing string, per the states above) with its lifetime; `account_login_code {device_id, phone}` answers the code to type on the phone. The slot is the device id, which is why pairing needs one: the bridge binds the login to a slot and there is nothing to bind to until the slot exists. Progress arrives as the `AccountState` push, not as a poll, so the screen waits on the push rather than asking again.

**A slot that is already linked does not need this screen.** If the chosen slot is already paired, pairing it again is refused by the bridge and the refusal is shown as it came. The way back to a session that has stopped is `account_reconnect {device_id}` on 10.30, which is a different thing from pairing and does not need the phone in hand.

**Gaps.** Passkey pairing needs a WebAuthn assertion the terminal cannot produce. The screen says `passkey pairing needs a browser` and offers QR instead.

### 10.3 Accounts

**Purpose.** Joney can hold several WhatsApp accounts because the backend can hold several sessions. This is where you switch or add.

**Regions.** A list in the middle 60 columns: one row per account, 2 lines each. Line 1: display name and phone. Line 2: state, account id, unread total.

**Keys.** `j/k`, `Enter` switch to this account (the whole UI reloads from that account's store), `n` add an account: it asks for a slot id (or offers `joney` when that one is free) and goes to 10.2, because there is no separate command that creates a slot - `account_login_qr {device_id}` binds the slot as it pairs, and until the pair finishes the slot exists only in that call, `Delete` remove the slot (confirm, says the session is destroyed), `r` reconnect, `l` log out (confirm).

**Data.** `account_list`, `account_login_qr {device_id}`, `account_login_code {device_id, phone}`, `account_logout {device_id}`, `account_reconnect {device_id}`, `device_remove {device_id}`.

**The last slot.** Removing the last slot leaves Joney with no account at all, which is a legal state and not an error: the screen closes, 10.2 opens, and the confirm says `this removes the last account · you will need your phone to pair again`. Everything cached for that account stays on disk until something clears it (10.32), because a removal is about the session and not about the history.

**Gaps.** These are accounts held by joney, not WhatsApp's linked-devices list. The screen is titled "Accounts" and says `these are the accounts joney holds, not the devices linked to your phone` in one `dim` line at the bottom.

**States.**

| State | Shows |
|---|---|
| One account | The screen is skipped; the rail shows a single avatar tile |
| Several accounts | The list, active one marked `accent` |
| A slot that was never paired | `not paired · Enter to pair` |
| A slot whose session died | `logged out · Enter to re-pair`, cached data still readable |
| Bridge unreachable | The list from the local cache, dimmed, banner above |

### 10.4 Chat list

**Purpose.** The home screen. Everything starts here.

**Commands.** `chats_list {archived}` fills the list, and it is the only read the list makes. `chat_get {chat_jid}` reads one row out of the daemon's own store, for a chat the list does not hold yet - opened from a notification or a deep link. Nothing about a chat needs a read after the fact: a whole chat arrives as `chat_upsert`, a pin, mute, archive or unread change arrives as `chat_flag_changed` carrying only the fields that changed, and a new message arrives as a message push the row is redrawn from. The list never re-queries because something moved.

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

**Rows, and what moves them.** The row is two lines and everything on it comes from the chat row except the preview and the badge, which come from the last message. Five rules keep it honest:

- **A chat that is open is read.** Messages arriving for the open chat, with the thread focused and at the bottom, do not raise the badge and do not bold the row. The badge counts what the user has not seen, not what arrived.
- **A preview never shows what the user cannot see.** A view-once message previews as `photo` or `video` with no content. A deleted message previews as `this message was deleted` and stays until the next message replaces it. A poll previews as `poll: ` and its question. A system line previews as its own text. Anything else previews as its `preview_kind`: the row prints one short word per kind in 2.1, so `image` draws `photo` and `voice` draws `voice note 0:12`, and a kind the row does not know prints its own name rather than nothing.
- **A send shows on the row it belongs to.** `send_queued` puts `queued` in `faint` after the preview; a failed `send_result` puts `failed · Ctrl-R to retry` in `danger` in the same place, and the row does not move.
- **The selection survives the list.** When the selected row leaves (a delete, an archive, a filter change), the selection moves to the next row, or the previous one when it was the last, and focus stays in the list. The list never empties its selection and never takes focus back to the rail.
- **Chips and the query compose.** The query filters within the active chip, so `unread` plus `rahul` means unread chats matching rahul. Archived chats are only in the archive view, and a query never pulls them back into the main list.

**New chat by number.** `Ctrl-N` opens a one-line prompt over the list. The number is checked with `contact_check {phone}` before anything opens, and that command answers exactly one thing: whether the number is on WhatsApp. `Enter` on a number that is opens a chat; nothing is written and no chat is created until a message is sent. The two refusals are `that number isn't on whatsapp` and `that isn't a number`, both under the field rather than in the status bar, because the field is where the mistake is.

**The JID is a derived value, and that is a placeholder.** `contact_check` answers `is_on_whatsapp` and no JID, and no command opens a chat by phone, so a chat with a number the store has never seen is addressed as `<digits>@s.whatsapp.net`, which **the daemon** derives from the digits - the UI never builds a JID. **The caveat, and it has a known failure mode:** a derived JID is right for an individual contact and wrong for an account WhatsApp addresses by a LID, and there the derivation fails in a way that reads as `that number isn't on whatsapp` when the number is. **The real fix is upstream:** the bridge's own `/user/check` resolves the JID and returns only the boolean, so the derivation is a placeholder until that reply carries the JID it already looked up. Until then this prompt opens what it can and says what it cannot, rather than failing at the first send.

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

**Data.** `chats_list {archived}` answers the rows, and every field the two lines need is on them: `jid`, `kind`, `name`, `last_message_at` (the sort key), `preview` and `preview_kind` (already truncated to 120 characters by the daemon, so the list never measures), `archived`, `ephemeral_secs` (0 is off), `labels`, `unread` (membership in WhatsApp's own Unread list, not a count), `unread_count` (`None` means unknown, drawn as a dot), `pinned`, `muted_until`, `draft` and `last_read_at`. Pinned and muted are local-only: the bridge accepts a pin and never reports one, so those two are the daemon's memory, not WhatsApp's. The label list for filters comes from 10.25. Previews are the bridge's own field, pre-truncated by the daemon to one line (2.3), so the list never measures or slices a body on a frame. `avatar {jid}` fetches a DM avatar when the avatar column is on.

**Gaps.** Preview, unread count, pinned and muted state are all local or fetched per row, as 3.2 says. Sorting is client-side: pinned first, then `last_message_at` descending. The backend returns chats in `last_message_at` order; the UI re-sorts for pinning and must not trust the incoming order.

### 10.5 Conversation

**Purpose.** Read and act on one chat.

**Commands.** `load_messages` for a page, `load_older {chat_jid, count}` when the oldest page in hand is the oldest the store has, `load_around {chat_jid, ts, limit}` for a jump into history, `chat_get {chat_jid}` for the header, `mark_read {chat_jid, up_to_message_id}` when the thread is opened and on each message that arrives while it is open. Leaving a chat is `chat_clear {chat_jid}` (the messages go, the chat stays) or `chat_delete {chat_jid}` (the chat goes, and it comes back if anyone writes again), and the two are offered as different rows with those words, never as "delete". The thread-level actions are `mark_unread {chat_jid}` and `message_pin {chat_jid, message_id, on}`. Everything else that can be done to one message lives in the menu, which is 10.12: this section does not keep a second list of them, because two lists of actions is two places for one of them to go missing.

A refused action says so where the menu is, not in the thread: the row is unchanged and the reason is in the status bar and under the menu row that failed (10.12). The thread itself only ever changes from a push, so a refusal leaves it exactly as it was.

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
│  │ rahul  you said: send me the logs                       │ │  quote block, 1..3 lines
│  │ here they are                                           │ │
│  └─────────────────────────────────────────────────────────┘ │
│  👍 2  ❤️ 1                                                 │  reactions, dim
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

**Scroll and focus.** These four rules are the ones a thread gets wrong, and each of them is a lie to the other person when it is wrong.

- **The viewport follows the bottom only if it was at the bottom.** A message that arrives while the user is at the bottom scrolls in. While they are scrolled up, nothing moves and the status bar counts: `3 new · End to jump`, cleared when they reach the bottom. A thread that jumps on every message is unusable in a busy group.
- **A page never moves the viewport.** Rows from `load_messages` or `load_older` are added above, and the position is kept by anchoring on the message that was at the top of the pane, not by an offset in rows: the row heights are not known until they are drawn.
- **`mark_read` needs focus and the bottom.** It is sent when the thread has focus and the viewport is at the bottom, and on each message that arrives while both are true. A window that is not focused, or a thread scrolled up, marks nothing: a read receipt for a message nobody saw is a lie to the person who sent it.
- **A push for another chat does not redraw this one.** It updates the list. Only `message_new`, the message pushes, `receipt`, `reaction_changed`, `poll_changed`, `send_queued` and `send_result` (the optimistic row is a row in this thread, so a failed send has to be able to turn it red), `media_progress`, `media_ready`, `presence`, `chat_presence`, `backlog`, `group_participants_changed` and `group_info_changed` for the open chat touch the thread (6.5).

**Draft.** The composer keeps one draft per chat, saved with `draft_set {chat_jid, text}` when the chat changes and after a pause in typing. Coming back to a chat restores it. There is one composer, so a draft belongs to the chat it was typed in, never to whichever chat is open when the send key is pressed.

**No avatar column.** The thread has no avatars: the sender line carries the name, and avatars belong to list rows (4.3). That is what keeps the thread two columns wider than a phone would be, and it is why a message can be measured from its own width alone.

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

**Data.** `load_messages {chat_jid, before, limit}` answers newest-first and the UI reverses it for display; `before` is a message id, exclusive, and is left out for the newest page. `load_older {chat_jid, count}` asks the phone for older messages that the store does not have yet, which is a different thing from paging what the store holds. `mark_read {chat_jid, up_to_message_id}`, `mark_played {chat_jid, message_id}`, `download_media {chat_jid, message_id, want}`, `typing {chat_jid, state}`, `draft_set {chat_jid, text}`.

**Gaps.** Ticks before any receipt event are `sent` only. Edits made before Joney's first run are unmarked (3.2). A delete-for-me removes the row entirely rather than leaving a tombstone, because that is what it means.

### 10.6 Search

**Purpose.** Find a message in one chat or across all of them, from the local index.

**Two modes, one visual language.** Both read the backend's local index, so both are instant and both work offline.

**Commands.** `search_in_chat {chat_jid, query, limit}` for the in-thread mode and `search_all {query, chats}` for the global one. Neither is a fan-out across chats: the index is one table, and the grouping the overlay draws is a grouping of the answer, not a query per chat. `load_around {chat_jid, ts, limit}` is what a hit 8,000 messages back loads, and it is the only way the thread reaches a place it never paged to.

**In-conversation (`Ctrl-F` in the thread).** A search line appears under the header and the thread filters to matching messages, term highlighted in `accent`, with `3 of 12` and `n`/`N` moving between matches and scrolling to each. `Esc` clears and restores the unfiltered thread. The query is scoped to the open chat, but not to the loaded window: the index covers everything the backend has stored for that chat, so a match 8,000 messages back is found and loads its page around itself.

**Global (`Ctrl-Shift-F`).** A full-pane overlay: query line, then results grouped by chat, newest first within each chat.

```
┌ Search all chats ────────────────────────────────────────────┐
│ invoice                                                      │
│ ──────────────────────────────────────────────────────────── │
│ Design crew                                           2 hits │
│   rahul  12 Dec  the invoice is attached                     │
│   me     12 Dec  sent the invoice to accounts                │
│ Accounts                                              1 hit  │
│   priya  9 Dec   invoice paid, thanks                        │
│ ──────────────────────────────────────────────────────────── │
│ 3 results in 12,480 messages on this device · esc to close   │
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

**Keys.** `Enter` jumps to the message in its chat and selects it, `j/k` move, `Tab` switches between hit groups, `Ctrl-G` next group, `Esc` closes.

**Data.** `search_in_chat {chat_jid, query, limit}` and `search_all {query, chats}`. There is no separate index-status command: what the index holds is what the footer counts, and it comes back with the answer. `backlog {chat_jid, count}` arrives when the phone has older messages this device has never seen, and `load_around {chat_jid, ts, limit}` is what a hit far back loads.

**A cap is always said out loud.** `search_all {query, chats}` caps how many chats are searched, and `search_in_chat` caps how many hits one chat answers with. Either cap can hide the message the person is looking for, so both are in the footer in the same breath as the count: `3 results in 12 of 40 chats searched` and `12 of 200 matches`. A silent cap turns "it isn't there" into a wrong answer, which is the one thing a search must never do.

**Gaps.** None, but the scope is honest: the index covers what has been synced to this device, not WhatsApp's entire history on the phone. The footer states the number of messages searched, which is the only honest way to present it.

### 10.7 Composer

**Purpose.** Everything about writing and sending.

**Commands.** `send_text {chat_jid, text, reply_to, mentions, client_id}`, `send_link {chat_jid, url, caption}`, `send_contact {chat_jid, name, phone}`, `send_location {chat_jid, latitude, longitude, name, address}`, `draft_set {chat_jid, text}` for the draft, and `typing {chat_jid, state}` while there is text in the box. `client_id` is the composer's own and comes back in `send_queued` and `send_result`: it is how the optimistic row finds itself again, so it is unique per send and never reused, including after a failure. A caption is a field of the link, not a separate message.

**Regions.** Pinned to the bottom of the thread, 3 rows when idle and up to 8 when the text grows.

```
│ reply to rahul: send me the logs                      ⌫ cancel  │  reply bar, only with context
│ rahul: shipped the build, here are the logs▌                    │  input, grows to 5 lines
│ enter send · ctrl-j newline · @ mention · ctrl-e emoji          │  hint line, dim
```

- **Reply bar.** 1 row, `accent_dim`, shows `reply to <name>: <first 40 chars>`, `⌫` or `Esc` cancels it.
- **Input.** Wraps at the pane width. Grows one row per line up to 5 rows, then scrolls internally. The cursor is the terminal cursor, at the insertion point.
- **Hint line.** Contextual: default is the send/newline hint; in edit mode it is `editing · enter save · esc cancel`; with a pending attachment it is `1 attachment · enter send · ctrl-o add another · esc remove`.
- **Edit mode.** Editing a message replaces the input content, the reply bar becomes `editing your message`, and the original message is dimmed in the thread with a marker.

**Several files are several messages.** The picker selects up to 10 (10.9) and the composer sends them one at a time, in the order they were picked, each with its own `client_id` and its own row: one send that carries ten files is ten things that can fail separately, and a single row would have to say which of them did. The hint line counts them (`3 attachments · enter send · ctrl-o add another · esc remove`), the caption applies to the first file only, and a failure on the fourth leaves the first three where they are.

**While it sends.** Six rules, and the first two are the ones that lose a person's words when they are wrong.

- **The input is never blocked.** A send clears the box and the message appears in the thread at once, so the next one can be typed while the first is still queued. Nothing the composer does waits for a send.
- **A failed send keeps its text on the row, not in the draft.** The text is on the failed row in the thread, and `Enter` on that row puts it back in the input. The draft for that chat is empty because the text was sent, so switching chats loses nothing and no half-sent message is ever typed twice.
- **`typing` is on a timer, not on every keystroke.** Sent on the first keystroke, refreshed at most every 10 seconds while typing continues, and cancelled on send, on clearing the box, on switching chats, and after 10 seconds with no key. Never sent for a chat that cannot be posted in.
- **The reply bar does not depend on the quoted message surviving.** If it is deleted before the reply is sent, the send still carries `reply_to`; if the daemon refuses it (`bridge_error`), the bar shows the refusal under the quote and the text stays in the input.
- **The limit is enforced on input, not on send.** At 65,536 characters the input stops accepting text, and the counter is shown from 60,000. A paste longer than that is truncated at the limit with `pasted 60,000 of 71,204 characters`, so nothing is silently dropped.
- **A paste keeps its newlines.** Pasted line breaks become newlines in the input, the same as `Ctrl-J`, and the composer grows to its five rows and then scrolls.

**States.**

| State | Shows |
|---|---|
| Empty | Placeholder in `faint`: `message <chat name>` |
| Draft restored | The draft text, and `draft restored` in the status bar once |
| Sending | Message already in the thread with `◌`; input cleared immediately |
| Queued (offline or pacing) | `queued · sends when connected` in the status bar, count on the right |
| Send failed | The row turns `danger`, the input is refilled only if the user asks with `Enter` on the failed row |
| Too long | `WhatsApp's limit is 65,536 characters` and the counter appears at 60,000 |
| Attachment too big | `that file is 68 MB, the limit is 50 MB`, the limit being the bridge's own, from `daemon_status`'s `caps` (10.27) |
| Not allowed | Announcement group and not admin: input replaced by `only admins can post here` |
| Rate limited | `pacing · next in 6s` right-aligned, input stays usable, messages queue |

**Keys.** Section 8.5.

**Data.** `send_text {chat_jid, text, reply_to, mentions, client_id}`, `typing {chat_jid, state}`, `diagnostics` for the rate-limit behaviour. The media size limits are the bridge's own, read from `daemon_status`'s `caps`, which is absent until the bridge answers (10.27). A paced send comes back as the `rate_limited` code with the bridge's own sentence in `message`, and the composer shows that sentence rather than composing its own.

**Gaps.** There is no delivery guarantee beyond what receipts report; a queued message that fails after a reconnect is reported once, not retried silently.

### 10.8 Emoji, sticker and GIF pickers

**Purpose.** Three pickers that insert into the composer and do nothing else.

**One overlay type, three datasets.**

**Emoji (`Ctrl-E` or `:` shortcode).** 8 columns of emoji at 2 cells each, 6 rows visible, a search line, and a recent row of 8 on top. `j/k` move by row, `h/l` by cell, `Enter` insert at the cursor, `Tab` cycles category, `Esc` close. Search accepts `:fire` and plain words (`fire`, `laugh`) against a bundled name table. The table ships in the binary, roughly 1,800 emoji, no network.

**Sticker (`Ctrl-S`).** A grid of stickers seen in this chat and in recent chats, 4 per row, each 8x4 cells. First frame only. `Enter` sends immediately (stickers are not captioned). A `+` tile opens the file browser filtered to `.webp`, `.png`, `.jpg`, `.gif`; the backend converts on send.

**GIF (`Ctrl-G`).** WhatsApp's GIF search is a client-side provider, not a session feature (3.2), so the picker is a **library**, not a search: GIFs previously sent or received in this chat and in recent chats, plus files from disk. A footer line states this plainly: `gifs come from your own history and files · whatsapp's gif search isn't available here`. Selecting one sends the file through `send_media {kind: gif}`, and the daemon puts `gif_playback` on the wire so it loops for whoever receives it. Sending it as `kind: video` would work and would arrive as a plain video that does not loop, which is the whole difference between a GIF and a video.

**States.** Loading (sticker grid first paint): empty grid, status bar `loading stickers…`. Empty: `no stickers in this chat yet` / `+ to send one`. Error: toast, grid keeps what it had.

**Data.** `send_media {kind: sticker}` for a sticker, `send_media {kind: gif}` for a GIF, and `diagnostics` for the rate-limit behaviour; for a size limit, `daemon_status`'s `caps`, which 10.27 explains is absent until the bridge answers. The emoji picker sends nothing: it inserts a character into the composer, and the composer sends it as text.

### 10.9 Attach and file browser

**Purpose.** Sending a file, image, video or document.

**Regions.** The file browser is a full overlay: 3 columns at ≥ 100 wide (path, entries, preview), 1 column below.

- Path line at the top, editable, with `~` expansion and Tab completion.
- Entries: directories first, then files. Each row: glyph by type, name, size, modified date in 12-hour form.
- Preview column: for an image, the half-block tile; for text, the first 12 lines; for anything else, size, type, and nothing else.

**States.** Loading a directory (fast, local): no announcement under 100 ms, `reading…` in the status bar beyond that. Permission denied: `can't read that folder` in the path line, previous directory kept. Empty folder: `empty`. Selected file too large: the confirm says so before sending.

**Flow.** `Enter` on a file opens a small confirm strip under the browser: `send report.pdf (2.1 MB) as a document · ctrl-o to add another · enter to send`. Images and video get a caption field; documents do not. `Enter` on a directory descends.

**Keys.** `j/k`, `h` up a directory, `l` or `Enter` into, `/` filter, `Space` select multiple (up to 10), `Enter` send, `Esc` close. `Ctrl-T` records a voice note while a file is selected, because the picker is the composer with a file in it. `Ctrl-B` is not offered here: `schedule_send` carries `text`, not a file.

**Data.** `send_media {chat_jid, path, kind, caption, reply_to, voice_note, view_once, client_id}`. `kind` is `image`, `video`, `gif`, `audio`, `voice`, `document` or `sticker`, and the picker picks it from the file rather than asking. `path` is a file on this machine and the daemon reads it at send time, so a file deleted between picking and sending is an `io` refusal with the path in it. `client_id` is the composer's, on the same rule as 10.7: it is how the optimistic row finds itself, and it is never reused after a failure. `caption` is only offered for images and video, and `view_once` only where the session supports it.

### 10.10 Voice notes

**Purpose.** Record, send and play a voice note.

**Record.** `Ctrl-T` in the composer starts recording: the composer's hint line becomes a recording strip with a live level meter (8 cells, 8 fps, only while recording), the elapsed time, and `enter send · esc cancel · ctrl-t stop`. It is not `Ctrl-R`: that is the global retry (8.2), and a key that means "retry" in one place and "record" in another is a key that eventually records over something the user meant to retry.

- Minimum duration 1 s; under that, `too short` and nothing is sent.
- Maximum from the bridge's own `max_file_size` in `daemon_status`'s `caps`; while `caps` is absent the strip warns at 80% of the configured default and the bridge's refusal is the authority (10.27).
- On send: the backend posts the file with `ptt=true`, which needs an ogg/opus encoder in the backend. If the backend reports the encoder is unavailable, the strip says `joney can't encode voice notes · send as audio file?` and `Enter` sends it as a normal audio file.

**Playback.** `Enter` on a voice note starts it: the waveform fills left to right in `accent`, the duration counts down, `Space` pauses, `Esc` stops. Playing sends `mark_played` once, which is what turns the blue mic into a played receipt for the sender. Only one audio plays at a time; starting another stops the first.

**States.** Recording, too short, transcoding, uploading (`uploading 40%`), playing, paused, played, unavailable (expired media: `this voice note expired`).

**Keys.** `Ctrl-T` starts and stops recording (8.2), `Enter` sends while recording and plays when not, `Space` pauses playback, `Esc` cancels a recording or stops playback.

**Data.** `send_media {chat_jid, path, kind: voice, voice_note: true, client_id}` for the send, `download_media {chat_jid, message_id, want: full}` to play one, `mark_played {chat_jid, message_id}` once when it starts. `voice_note` is what makes the file a voice note rather than an audio attachment, and it is a separate field from `kind` because the bridge reads it that way.

### 10.11 Media viewer

**Purpose.** Looking at one thing properly.

**Image.** Full pane minus status bar. The image is drawn as large as fits, preserving aspect ratio, at 2 pixels per cell. `+`/`-` step through three zoom buckets (fit, 1x cells, 2x cells), each a separate decode at that bucket's size and each cached separately. `o` opens the original in the OS viewer. Caption, sender, and time in the status bar.

**Video.** No playback. Poster frame if present, duration, size, `o` opens the OS player, `y` copies the path.

**Document.** Metadata block (name, type, size, sender, time) and, for text-ish types, the first 200 lines in a scrollable pane, read by the UI from the file in the media cache - there is no extraction field on the wire, and the file is already local by the time the viewer opens it. `o` opens it, `y` copies the path, `s` saves it to a chosen directory.

**Location.** No map tiles. Name, address, coordinates, and `o` opens the coordinates in the OS map handler.

**Contact.** Name, phone, and `Enter` opens a chat with them. Whether the number is on WhatsApp is the one thing `contact_check {phone}` answers - `contact_info {jid}` does not carry it, so a screen that read it there would be reading a field that does not exist. When the check says no, the viewer says `not on whatsapp` and `Enter` opens nothing rather than a chat that cannot send. Opening a chat for a number the store has never seen needs the JID the daemon derives (10.4).

**Paging.** `[` and `]` move to the previous and next media in the same chat without closing the viewer, and each one is fetched the same way. That is the only navigation here: a viewer with a back button to the thread and no way forward is a viewer people stop opening.

**States.** Downloading (`downloading 62%` in the status bar, the pane shows the placeholder tile), failed (`couldn't download · r to retry`), expired (`this media is no longer available`), unsupported (`can't preview this type · o to open it`).

**Keys.** `+`/`-` step the three zoom buckets, `o` opens the original in the OS handler, `y` copies the path, `s` saves a document, `[`/`]` previous and next media in the chat, `r` retries a failed download, `Enter` plays a voice note or opens a chat from a contact card, `Space` pauses, `Esc` closes.

**Data.** `download_media {chat_jid, message_id, want}` where `want` is `thumb` or `full`: `thumb` is what the message row's tile uses, `full` is what this screen asks for. The reply carries `file_url` under the media cache, so the viewer reads a local path and never holds the bytes. Asking for `full` on something already cached at `thumb` downloads it again, which is the intended behaviour: the cache is keyed by what was asked for, not by what it hopes to find.

### 10.12 Message actions and message info

**Purpose.** Everything that can be done to one message, and what is known about it.

**Commands.** `message_info {chat_jid, message_id}`, `message_pin {chat_jid, message_id, on}`, `react` and `unreact {chat_jid, message_id}`, `star {chat_jid, message_id, on}`, `edit {chat_jid, message_id, text}`, `forward {chat_jid, message_id, to_jid}`, and the two deletes: `revoke {chat_jid, message_id}` for everyone and `delete_local {chat_jid, message_id}` for this device. The two deletes are different commands with different consequences, and the menu must not offer one and send the other.

**Actions.** `Space` on a message, or `Enter` on a text message, opens a menu anchored to the row:

```
│ react        e
│ reply        r
│ forward      f
│ star         s
│ pin          p
│ copy         y
│ edit         E     (own, under 15 min)
│ delete for everyone   d   (your own, or anyone's as an admin; confirm)
│ delete for me         D
│ info         i
```

Unavailable actions are present but `faint` with the reason in the status bar on selection (`edit window closed`). Destructive actions route through a confirm (7.3).

**Info.** An overlay, 50 columns: sender name and JID, time in full, message id (copyable with `y`), delivery state for own messages with the time of each receipt, edit history when the backend has it (old text in `dim`, newest first), and whether it is starred locally.

**Two deletes, two rows.** `revoke` deletes for everyone and cannot be taken back; `delete_local` deletes on this device and leaves the message where it is for the other person. They are two rows in the menu with those words, never one row called "delete" with a follow-up question, because the question is the part people answer without reading. Only `revoke` confirms: it is the one that changes what somebody else sees.

**Reacting again removes the reaction.** `react` adds one and `unreact` takes one off; the menu shows `remove reaction` when this account has one on that message, so the key that put it there is the key that takes it away. The reaction strip under the message shows the whole set, replaced by `reaction_changed`, so nothing is counted twice.

**Forwarding can go to several chats.** `forward {chat_jid, message_id, to_jid}` takes a list, so the picker is a multi-select and one confirm covers all of them. A forward that fails for one target says which one and still delivers the rest.

**A menu does not outlive its message.** If the message is deleted or revoked while the menu is open (`message_deleted`, `message_revoked`), the menu closes with `that message is gone` in the status bar. An action sent against a message that no longer exists is the one refusal that cannot be shown on the row it belongs to, because the row is gone.

**Data.** `react` and `unreact`, `star`, `message_pin`, `forward`, `edit`, `revoke`, `delete_local`, `message_info`. Every one of them is a row in the menu, and the menu is the only place they are listed.

**States.** Every action here can be refused, and the refusal is specific: `only admins can delete for everyone` (permission denied, the row disabled with the reason under it), `that message is gone` (`not_found`, and the row drops out of the thread), `WhatsApp refused that` plus the bridge's sentence (`bridge_error`). The menu stays open on a refusal and closes on success: an action that failed behind a menu that vanished is a user who does not know whether it happened.

### 10.13 Polls

**Purpose.** Creating a poll, voting in one, and reading results. One surface, three modes.

**Compose.** `Ctrl-P` in the composer when the input is empty opens the poll dialog, 56 columns:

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
│ ctrl-enter send · enter next option · esc cancel    │
└─────────────────────────────────────────────────────┘
```

- `Enter` on a non-empty last option adds a new one. `Backspace` on an empty option removes it, never below two.
- `max answers` steps 1 to 12 with `‹ ›` or `+`/`-`; the hint under it changes with the value (`only one answer`, `up to 3 answers`).
- `Ctrl-Enter` sends. It is disabled, with the reason in the hint line, until the question and two options are non-empty.
- The poll is sent as a message in the chat, so it appears optimistically like any other send.

**Vote.** `Enter` on a poll message opens it full width, 60 columns:

```
┌ lunch on friday? ───────────────────────────────────┐
│ rahul · 2 answers allowed                           │
│                                                     │
│ ▇▇▇▇▇▇▇▇▇▇▇▇  pizza                        6  55%   │
│ ▇▇▇▇▇▇▇▇      biryani                      4  36%   │
│ ▇             momos                         1   9%  │
│                                                     │
│ x select · enter submit · esc close                 │
└─────────────────────────────────────────────────────┘
```

- Options the account voted for carry a `✓` and `accent` on their bar.
- `x` toggles the option under the cursor. Selecting more than `max_answers` moves the oldest selection off rather than refusing the key, and says `that's 2, your limit` once in the hint line.
- `Enter` submits the current selection, or withdraws the vote if nothing is selected. The bars update optimistically and revert on failure.
- Voter names: `v` expands the voter list under an option, loaded on demand. If the backend has no voter list for a poll, `v` is absent rather than empty.

**Results on the message itself.** In the thread, a poll renders as the question, then up to 3 option rows with a compact bar (12 cells), count and percentage, and `and 2 more · enter to open`. A closed poll says `poll closed`. A poll the account created says `your poll` in `dim`.

**States.**

| State | Shows |
|---|---|
| Composing, invalid | Send disabled, reason in the hint line |
| Sending | The message in the thread with `◌` |
| Send failed | Row turns `danger` with the poll still on it, `not sent · enter to retry`; `Enter` on that row reopens the dialog with its question and options, the way a failed text send keeps its text on the row (10.7) |
| Voting | Bars update immediately, `saving vote…` in the status bar for the round trip |
| Vote failed | Bars revert, toast `couldn't record that vote` |
| No votes yet | `no votes yet` under the question, bars at zero |
| Closed | `poll closed`, bars frozen, `x` does nothing and says so |
| Loading voters | `loading voters…` in the status bar, the list keeps its previous content |

**Keys.** Compose: `Enter`, `Backspace`, `Tab` between fields, `Ctrl-Enter` send, `Esc` cancel. Vote: `j/k`, `x`, `Enter`, `v`, `Esc`.

**Data.** `send_poll {chat_jid, question, options, max_answers, client_id}`, `poll_vote {chat_jid, message_id, options}` where an empty array withdraws the vote, and the poll itself rides on `Message`. A change arrives as the `poll_changed` push carrying the whole poll, so the block is replaced rather than merged: two people voting at once is normal, and a merge would double-count the one who voted twice.

**Gaps.** None for polls. They are fully available.

### 10.14 Contact info

**Purpose.** Who am I talking to.

**Commands.** `contact_info {jid}` for the row itself, `avatar {jid}` for the picture, `presence_subscribe {jid}` for the online line, `business_profile {jid}` when the contact is a business account, `block {jid, on}`, `chat_clear {chat_jid}` behind `x`, and `contact_list` for the address book behind "add to contacts" and for the picker that starts a chat with someone who has never written.

**Regions.** The info pane, 34 columns.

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
│ c  voice call        not yet   │
│ b  block                       │
│ l  add to label                │
│ x  clear chat                  │
└────────────────────────────────┘
```

**States.** Loading (`loading…` in the status bar, the name from the chat row shown at once). No about (`no about`). No avatar (`initials`). Blocked (`blocked · b to unblock` in `danger`). Not on WhatsApp (`not on whatsapp` where the presence line is). Business (`business account` plus `view profile` when the backend returns business data).

**Keys.** `m` message, `c` call, `b` block/unblock (confirm), `l` labels, `x` clear chat (confirm), `y` copy number, `Esc` close. `c` does not place a call: `call_start` answers `unsupported`, and no screen sends it, so the key puts `calls aren't supported yet` in the status bar the way the call log does (10.21). A key that exists and explains is honest; a key that fails after the press is not.

**Data.** `contact_info {jid}` for the name, the phone, the about and whether it is a business account - and for nothing else: it carries no presence and no registration flag. The online line is `presence_subscribe {jid}` when the pane opens, drawn from the `presence` push (6.5). `avatar {jid}` for the picture, `business_profile {jid}` when the contact is a business account, and `block {jid, on}` to block or unblock. There is one blocking command and `on` is the whole of it: `block {jid, on: false}` is unblock, and a second command for it would be two ways to do one thing.

`not on whatsapp` comes from `contact_check {phone}`, which answers that one boolean and nothing else. `contact_info` cannot answer it, so a screen that looked for the flag there would be reading a field that does not exist - and this section said it did until it was checked against the struct.

**Gaps.** No common-groups list: a linked device is not given the intersection cheaply, so that section is absent rather than empty.

### 10.15 Group info

**Purpose.** What this group is, before touching it.

**Commands.** `group_info_from_link {link}` for a group the user has been sent a link to and is not in yet, `group_export_participants {jid}` for the member list as a file, `groups_list` for every group the account is in (from the bridge, not from the chats seen so far), and `contact_info {jid}` for the row that opens a person. Joining is `group_join {link}` after that preview, and it is the one command here that can refuse for a reason the user must read: an invite link can be expired, revoked, or for a group that has reached its size, and each of those is a `bridge_error` whose message is the only thing that says which.

**Regions.** The info pane, or a full screen when the pane is narrow.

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
│ a admin panel · i invite       │
│ e edit · L leave               │
└────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Loading | Name and counts from the chat row, `loading members…` in the status bar |
| Empty topic | `no topic` and `e to add one` |
| Pending requests | `3 waiting` row in `warn`, `Enter` opens 10.16's request list |
| Not a member any more | `you're no longer in this group`, pane read-only |
| Restricted info | `only admins can see the member list` where the list would be |
| Invite link not readable | `only admins can read the link` where the link would be, and `i` says the same in the status bar - the same rule 10.16 states for its invite row |
| Member without a name | Phone digits when known, else `member ··1234` from the JID's tail, never a raw `@lid` |

**Keys.** `a` opens the admin panel (10.16), `i` invite link (show and copy), `e` edit menu (name, topic, photo), `L` leave (confirm), `j/k` scroll, `Enter` on a member opens their contact info, `Esc` close.

**Data.** `group_info {jid}` answers the group and its members in one reply: the name, topic, `participant_count`, `admin_count`, the settings (`is_locked`, `is_announce`, `is_ephemeral`, `disappearing_secs`, `is_join_approval_required`, `member_add_mode`) and a `participants` list. `group_participants {jid}` is a refresh of that list alone, not the first read: a screen that asks for both on open does twice the work to draw one header. The reply also carries `is_parent` and `linked_parent_jid`, which is the only way a group can say which community it belongs to: when they are set the pane shows that line and opens 10.17, and when they are not the line is absent rather than empty.

`group_invite {jid}` is the link, `group_set {jid, field, value}` writes one setting, `group_leave {jid}` leaves. The settings are read from `group_info` and written with `group_set`, so the screen never guesses a value it can read.

### 10.16 Group admin

**Purpose.** Every administrative action, each with the confirmation it deserves. This is a full screen, not a pane: 72 columns, sections stacked, one line per action with its current value on the right.

**Commands.** `group_create {name, participants}`, `group_photo {jid, path}`, and the per-member and per-setting commands the rows send. Joining is not here: a link is opened with `group_info_from_link` and joined with `group_join` in 10.15, which is where a refusal about an expired, revoked or full link is read.

```
┌ Admin · Design crew ────────────────────────────────────────┐
│ members                                                     │
│   a  add members                              3 selected    │
│   r  remove members                                         │
│   p  promote to admin                                       │
│   d  demote to member                                       │
│   J  join requests                                 3 waiting│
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
| `J` | Join requests | A list, `Enter` approves one, `r` rejects, each action confirmed once per person |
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
| Not an admin | The screen opens read-only: settings rows `faint`, admin keys explain `only admins can do this` in the status bar, `L` still works, and `c` copies the link only where it is readable - see the next row |
| Action in flight | The row shows `…` in `dim` on the right; the rest of the screen stays usable |
| Action succeeded | Row updates in place, toast with the result |
| Action refused by WhatsApp | Toast with the reason, the row reverts |
| Invite link not readable | `only admins can read the link` where the link would be |
| Photo upload too big | `that image is 4.1 MB, the limit is 2 MB` in the confirm, before upload |
| Requests list empty | `no one is waiting to join` |

**Keys.** As the table, plus `j/k` to move, `Enter` to activate, `Esc` back to group info. `j` moves and `J` opens the requests list: the table had taken `j`, and a screen cannot use one letter for two things.

**Data.** `group_set {jid, field, value}` for every setting, where `field` is one of the group's own field names rather than a label. The photo row sends `group_photo`; `group_set` with `field: photo` forwards to the same call, so the screen picks one and never both. Then `group_add {jid, participants, send_invite}` (`send_invite` is the field behind the "send invites instead" choice, so the picker sends one command either way), `group_remove {jid, participants}`, `group_promote {jid, participants}`, `group_demote {jid, participants}`, `group_requests {jid}`, `group_request {jid, participant, approve}`, `group_invite {jid}`, `group_revoke_invite {jid}`, `group_leave {jid}`, and `group_export_participants {jid}` for the export row: it builds the CSV from the participant list and answers the path with a count. `group_export {jid}` is the bridge's own CSV of the same list, written to the same directory, so the two are one artifact by two routes and the screen sends one of them - the first, because it can say how many rows it wrote.

**One change, one announcement.** Every action here is answered twice: once by the command's own reply, and again by `group_participants_changed` or `group_info_changed` when the change comes back from the phone. The row updates from the reply, the push is applied to the same row without a second toast, and the toast names what happened once. Two announcements for one change reads as two changes, which is how a person comes to believe they removed somebody twice.

**Losing admin while the screen is open.** Admin rights can go while this screen is showing: somebody else demotes the account. When that arrives, the screen re-renders in the read-only state in place, keeps the selection and the scroll, and puts `you are no longer an admin of this group` in the status bar once. It does not close and it does not silently drop the keys.

**Leaving is one action in two places.** `L` here and `L` on group info (10.15) are the same command and the same confirmation, because a person who leaves twice has left a group they were still in.

**Gaps.** None. Every action here is achievable.

### 10.17 Communities

**Purpose.** What a community is, as far as a linked device can see it - which is one group, not a tree.

**Commands.** `group_info {jid}` for the group that belongs to a community, and nothing else. `community_info` answers
`unsupported`: the bridge says whether a group belongs to a community and cannot list one, so the parent and the
sub-groups cannot be enumerated. `community_link` and `community_unlink` are refused for the same reason and this
screen does not draw them.

**Regions.** A single pane, opened from a group whose `linked_parent_jid` is set (10.15). It shows that group's name,
description and member count, the community it belongs to, and one `dim` line that says the rest of the community
cannot be read from a linked device. There is no sub-group list, no community header and no tree.

**States.**

| State | Shows |
|---|---|
| Loading | `loading group…` in the status bar, the name from the chat row at once |
| Not a community | `this group isn't part of a community` and a link back to 10.15 |
| Sub-groups unreadable | One `dim` line, always: `this device can't list a community's groups` |
| Restricted | `only admins can see the member list` where the list would be |

**Keys.** `j/k`, `Enter` opens the group as a chat, `Esc` back.

**Gaps.** Listing a community is the gap: `community_info` refuses, so the parent and sub-groups cannot be read and
this screen shows one group rather than a community. Creating a community and administering one are unavailable for
the same reason (3.2). A tree drawn here would be a tree with one node in it.
### 10.18 Channels

**Purpose.** Following and reading channels.

**Commands.** `newsletters_list`, `channel_info {channel_id}`, `channel_messages {channel_id, before, count}`, `channel_directory {view, query, cursor}`, `channel_follow {channel_id, on}`, `channel_mute {channel_id, on}`, `channel_live_updates` (the subscriptions this device holds), `channel_subscribe_live_updates {channel_id}`, `channel_unsubscribe_live_updates {channel_id}`, `channel_message_updates` and `channel_download`. A subscription is a promise the bridge keeps on this device, so the screen shows what is subscribed rather than what the user once asked for: `channel_live_updates` is the truth, and it is re-read when the screen opens.

**Regions.** Rail section 2. The list is channels: name, subscriber count, last post time, `⌦` when muted. The thread is the channel: posts as messages, with reaction counts under each post, and `views`/`forwards` only when the account owns the channel.

```
│ Design Weekly · 48.2k subscribers            ⌦        i      │
│ ──────────────────────────────────────────────────────────── │
│                    12 December                               │
│  new drop: the winter set                                    │
│  four pieces, all in the store now                           │
│  👍 214   ❤️ 88                           2.1k views        │
```

**Channel info pane.** Name, description, subscriber count, verification, invite code, mute toggle, follow/unfollow, and `owned` with an `edit` action when this account created it.

**Find channels.** `Ctrl-F` in the channel section opens the directory: search line, a `view` row of chips (Recommended, Trending, Popular, New, Featured), category filters, and results with name, description and subscriber count. `Enter` opens, `f` follows. Paging follows the backend's cursor.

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
| Post reaction attempted | `reactions on channels can't be sent from a linked device` in the status bar, nothing else happens |

**Keys.** `f` follow/unfollow, `m` mute, `i` info, `Enter` open, `Ctrl-F` directory, `j/k`, `Esc`.

**Data.** `newsletters_list` for the channels this account follows or owns, `channel_info {channel_id}` for one, `channel_messages {channel_id, before, count}` for its posts paged backwards, and `channel_directory {view, query, cursor}` for finding new ones - the directory is **paged by cursor**, so the screen asks again while the cursor comes back rather than loading every channel on WhatsApp.

`channel_follow {channel_id, on}` and `channel_mute {channel_id, on}` each do both directions with one flag, the same rule as `block`: there is no separate unfollow or unmute command, and inventing one would be a second way to do one thing.

The live-update family is about counters, not posts: `channel_live_updates` lists the subscriptions this device holds, `channel_subscribe_live_updates {channel_id}` and `channel_unsubscribe_live_updates {channel_id}` change them, `channel_message_updates {channel_id, after, count}` asks what changed after a point, and `channel_download {channel_id, server_id}` fetches one post's media. A subscription is a promise the bridge keeps on this device, so the screen shows what `channel_live_updates` says rather than what the user once asked for.

**Gaps.** Reacting to posts is unavailable (3.2); counts are shown instead. Views are only reported for channels the account owns, so non-owned channels show no view count at all rather than a zero.

**And ownership is not on the wire, which is the larger gap.** The bridge's newsletter row is id, name, description, invite, subscribers and verification, and says nothing about who created the channel; non-zero `views` are a hint at it, not a flag, and a channel with no posts has none. So `owned` in 2.1 has no source: the owner panel (10.19) and the owner-only counters wait on a row that says who owns the channel. Until it does, the panel can only open for a channel this app created and recorded itself, and a channel created on the phone never shows it. Channel art is in the same position - `picture_url` has no field either, so the tile falls back to initials.

### 10.19 Creating and owning a channel

**Purpose.** The surfaces a channel owner needs, since creating one is achievable.

**Create.** `n` in the channel section opens a 52-column dialog: name (required, 1 to 25 characters) and description (optional, up to 512). `Ctrl-Enter` creates. On success the channel is opened and its info pane says `you own this channel`.

**Owner panel.** `e` on a channel this app knows it owns opens a panel - and 10.18's gap is why that is not every channel it owns. It holds what works: the invite link, copyable, and a `views` summary for recent posts. It does not hold rename, description or picture, because `channel_update` answers `unsupported` - the bridge can start a channel and cannot change one - so those rows say `edited on the phone` and are not controls. A panel of two working rows is honest; a panel of five where three refuse after the press is the thing 3.3's corrected row exists to prevent.

**States.**

| State | Shows |
|---|---|
| Create: name empty | `Ctrl-Enter` disabled, `a name is required` in the hint |
| Create: terms not accepted | `WhatsApp needs you to accept channel terms in the app first`, with the app's exact wording, and the dialog stays open |
| Create: failed | Toast with the reason, dialog stays open with the text intact |
| Owner edit in flight | The row shows `…`, the rest stays usable |
| Not the owner | `only the owner can edit this channel`, and the panel is not offered |
| Editing attempted elsewhere | `a channel's name and description are edited on the phone` in the status bar |

**Keys.** `n` new, `e` owner panel, `Enter` save, `Esc` cancel.

**Data.** `channel_create {name, description}`, which answers the new channel as `channel_info` does, and `channel_info {channel_id}` to read a channel back. There is no update: `channel_update` exists in the contract and answers `unsupported`. And `channel_info` does not say who owns the channel - that is 10.18's gap - so `e` opens on what this app knows it created, not on a flag the reply carries.

**Gaps.** Creating works; editing does not, because the bridge has no route that changes a channel (3.3, corrected). Deleting a channel is not exposed either, and is not offered. The third is ownership itself: nothing on the wire says who created a channel, so the panel can only open where this app recorded that it did.

### 10.20 Status

**Purpose.** Post a status, and manage what you posted.

**Commands.** `load_messages {chat_jid: status@broadcast}` for your posts, `send_status` to post one, `delete_status {post_id}` to take one down, and `privacy_get` for who may see them. `status_list` and `status_privacy` both answer `unsupported` - see Gaps - so this screen reads the status chat the posts are stored in rather than a projection of it.

**Regions.** Rail section 2, status item.

```
┌ Status ─────────────────────────────────────────────────────┐
│ text status                                                 │
│ ┌─────────────────────────────────────────────────────────┐ │
│ │ type your status…                                       │ │
│ └─────────────────────────────────────────────────────────┘ │
│ background  ▮ ▮ ▮ ▮ ▮ ▮    font  ▾    a attach a file       │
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
| Empty text | Post disabled, `write something or attach a picture or a video` in the hint |
| Too long | Counter appears at 600 characters, limit 700, post disabled past it |
| Posting | `posting…` in the status bar, the button text becomes `posting` |
| Posted | Row appears at the top of your posts with the right time |
| Failed | Toast with the reason, text kept |
| Media too large | Size checked before upload, message names both numbers |
| Deleting | Confirm: `delete this status? it disappears for everyone who hasn't seen it.` |
| Expired | Posts older than 24 hours drop off the list on their own; no tombstone. The screen decides that from `ts`, because nothing tells it |

**Keys.** `Enter` post, `a` attach, `Tab` move between background, font and attach, `d` delete the selected post (confirm), `j/k`, `Esc`.

**Data.** `send_status {kind, text, path, background, font, client_id}` where `kind` is `text`, `image` or `video`; `delete_status {post_id}`, which revokes on the status chat; `load_messages {chat_jid: status@broadcast, before, limit}` for your posts, because that is where they are stored; and `privacy_get`, whose `status` field is the audience. There is no status push: a post is confirmed by `send_result` carrying the composer's `client_id`, and a status deleted elsewhere is discovered by re-reading the chat, not by a notification.

**Four things this screen must not invent.**

- **Expiry is decided from the post's own time, not by a timer.** A status is live for 24 hours, so a row is drawn only when its `ts` is inside that window, and the list is re-read when the screen opens. It does not run a timer that removes rows: a terminal left open overnight would then disagree with the phone about what is still live, and the disagreement would be invisible until somebody replied to a status that was gone.
- **A post is one kind or the other.** `kind` picks: a text status carries `text` with `background` and `font`; an image or a video carries `path` and a caption in `text`. A status is never both, so the composer disables the text box when a file is attached rather than sending a field that will be ignored.
- **Privacy is read, never written.** The audience comes from `privacy_get`'s `status` field and the control is read-only, saying `change it on the phone` - the write does not exist (3.2), and `status_privacy` answers `unsupported` because it is the same setting under another name. This screen does not re-send or delete a live status when the audience changes on the phone: it has no way to know who already saw it.
- **Nothing posted yet is a state, not an empty list.** `you haven't posted a status` with `write one above` in the hint, because an empty table under a working composer looks like a failure.

**Gaps.** There is no `status_list`: it answers `unsupported`, with the daemon's own note that the posts do arrive as messages on the status chat and what is missing is a projection, not the data. So this screen reads the chat and filters to its own posts, and computes expiry from `ts`. `status_privacy` is the other: it answers `unsupported` because it is `privacy_get`'s `status` setting under another name, and the write is not built.

### 10.21 Calls

**Purpose.** A declared surface, visibly unsupported in this build.

**Commands.** None. `call_reject`, `call_state`, `call_start`, `call_answer` and `call_hangup` all answer `unsupported` in this build, so this screen sends nothing at all: the band is drawn from the `call_offer` push, and the log from stored rows. `Ctrl-X` clears the band on this screen and tells the phone nothing, which is the honest version of a decline that would return an error. The band is drawn from the `call_offer` push (`call_id`, `from_jid`, `group_jid`). A builder who wires `call_answer` to a key has built the answer button this screen exists to not have.

Calls exist in the protocol as 1:1 voice, beta. The voice media path is a large piece of work on its own, and it is not part of this build. The surface exists anyway, because a WhatsApp client that silently has no calls is more confusing than one that says what it is.

**Incoming call.** A band across the top of the frame, `warn`:

```
│ ☎  rahul · incoming voice call · calls aren't supported yet · ctrl-x hide │
```

`Ctrl-X` hides the band here; nothing is sent, so the call is still ringing on the phone. Nothing else is offered. There is no ringing screen, no answer button that would fail after the user pressed it, and no audio that pretends to connect.

It is not `Ctrl-D`, which is what the app would use if it could answer: 8.4 forbids binding `Ctrl-D` outside a list, because some terminals read it as end-of-file and the app would lose its input, and a call band is not a list. The decline key has to be one that cannot close a terminal.

**Call log.** Rail section 3 lists recorded calls: name, time, `missed` in `danger`, duration when known. `Enter` on a row says `calls aren't supported yet` in the status bar.

**States.** Missed while away (a row appears in the log, no toast), band hidden (it goes, nothing is sent, nothing is logged), unsupported action attempted (one status bar line), calls disabled by the backend (`calls are disabled in this build` in the log's footer).

**Keys.** `Ctrl-X` hides the band, `j/k`, `Enter` (explains), `Esc`.

**Data.** the `call_state` push and the stored call rows, and nothing else: every call command returns `unsupported` until the media path lands.

**Gaps.** Everything: this screen sends no command at all, so the band can be hidden and the log read, and nothing else. Written on screen, once, in the band and in the log footer.

---
### 10.22 Settings

**Purpose.** Everything configurable, with the line between what WhatsApp owns and what Joney owns drawn on every row.

**Commands.** `presence_set {available}` for the online switch - it stops the phone's push notifications while it is on, and the row says so - and `presence_subscribe {jid}` for the online state of the people in an open thread. The Storage section reads `storage_info` and clears with `clear_cache {what}`, which takes a kind rather than a flag, so the screen says which kind each row clears.

**There is no settings command.** Nothing in the protocol writes a setting: WhatsApp's own settings are read (`profile_get`, `privacy_get`) and changed on the phone, and Joney's own are this app's file, not the daemon's. So every `joney` row on this screen is written by the interface itself and read by nobody else, and a builder must not go looking for a command to save one. What the daemon does read from its config is its paths and its bridge url, which this screen shows and does not edit.

Rail section 4. Left column: sections (Profile, Privacy, Notifications, Appearance, Storage, Accounts, Presence, Calls, About). Right: the section's fields. Every row shows its owner: `whatsapp` for things the session writes, `joney` for local settings, `read-only` where nothing can write.

**States.**

| State | Shows |
|---|---|
| Loading | `loading settings…` |
| Unsaved changes | `unsaved · ctrl-s` in the status bar |
| Save failed | `couldn't save: <reason>` in the row and the status bar, value reverted |
| Read-only row focused | `this is read-only` in the status bar, no toggle responds |
| No account | Sections that need one are `faint` with `not connected` on the right |

**Keys.** `j/k`, `Enter` edit or toggle, `Ctrl-S` save a text field, `r` reset a row to default, `Esc` back.

**Data.** `profile_get`, `privacy_get`, `account_list`, plus Joney's own settings file.

### 10.23 Profile and photo

**Purpose.** Your own identity as other people see it.

**Commands.** `profile_get` for the name and the about, `avatar {jid}` for the picture - `profile_get` carries no photo, and asking `contact_info` for your own profile is asking a contact-shaped reply for your own - `profile_set {field, value}` to write one of them, and `profile_photo_remove` to take the picture off. Removing a photo has no confirmation the other side can see: it disappears for everyone, and the screen says so before it sends.

**Regions.** The Profile section, 60 columns.

```
┌ Profile ────────────────────────────────────────────────────┐
│      ▛▀▀▀▀▜                                                 │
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
| Photo upload | `uploading…` on the row, progress in the status bar |
| Photo too large | `that image is 4.1 MB, the limit is 2 MB`, nothing uploaded. The limit is the bridge's own and is not on the wire yet - `daemon_status`'s `caps` when it lands (10.27) |
| Upload failed | Toast, previous photo restored |
| Remove photo | Confirm: `remove your profile photo? contacts will see initials.` |

**What the writes do and do not do.**

- **A write is confirmed by its reply.** The row shows `saving…` where the value was, keeps the old value until the reply, and only then shows the new one. Nothing here is optimistic: a name that appears changed and was refused is a name the user will not try again.
- **Removing a photo changes nothing for anyone who already has it.** Contacts with a cached avatar keep showing it until their client refetches, and the screen says so under the confirm rather than implying the picture is gone everywhere at once.
- **A photo is a path, and the file is read at send time.** If the file moves or is unreadable between the picker and the send, the refusal is `io` with the path in it, and the previous photo stays.

**Keys.** `e` edit the selected field, `c` change photo (file browser, images only, square crop preview), `Delete` remove photo (confirm), `Enter` save, `Esc` cancel.

**Data.** `profile_get`, which answers jid, phone, name, about and `is_business` and nothing else; `avatar {jid}` for the picture, cached as a 32x32 blob (9); `profile_set {field, value}` where `field` is `pushname`, `about` or `photo`; and `profile_photo_remove`. A photo is a **path**: the value is a file on this machine and the daemon reads it and uploads it, because bytes do not belong in a JSON command. There is no push for a profile change: `profile_set`'s reply is the confirmation, and a change made on the phone is discovered by re-reading `profile_get`.

### 10.24 Privacy

**Purpose.** Read the account's privacy settings. This build cannot change them: the bridge reads them and has no route that writes one, so the change is made on the phone and the screen says so rather than offering a control that would fail.

**Commands.** `privacy_get` answers the settings in the transport's own words, never in an enum of ours, because a wrong mapping silently sets the wrong thing: `last_seen`, `profile_photo`, `status`, `read_receipts`, `group_add`, and two fields that matter more than they look. **`about`** is a sixth setting the reply carries but cannot fill - the client's model does not name it, so the daemon cannot tell a setting the bridge left out from one it never sent, and it answers empty; the row is drawn only when it has a value, never as a blank setting that looks like "nobody". **`writable`** is the other, and it is false: `privacy_set {field, value}` answers `unsupported` whatever that flag says, so nothing here may be wired to a write - the row would move, the write would fail, and the user would believe a setting had changed that had not. `status_privacy` answers the same way and points at this reply.

**Regions.** The Privacy section, one row per setting with its value on the right. There is no change column, because there is nothing to change here.

```
┌ Privacy ────────────────────────────────────────────────────┐
│   last seen            everyone                             │
│   profile photo        contacts                             │
│   status               contacts                             │
│   read receipts        on                                   │
│   group add            contacts                             │
│                                                             │
│ read from the bridge · changed on the phone                 │
│ read receipts off also stops you seeing other people's.     │
└─────────────────────────────────────────────────────────────┘
```

**States.**

| State | Shows |
|---|---|
| Loading | `loading privacy…` |
| Read | One row per setting, value right-aligned |
| Bridge unreachable | `couldn't read privacy · Ctrl-R to retry`, and nothing else |
| Unsupported value | The raw value as the bridge sent it, never blank |
| Read receipts off | The consequence line under the rows, in `dim` |

**Keys.** `j/k`, `Ctrl-R` to re-read, `Esc` back. Nothing on this screen is editable, so nothing here opens a menu.

**Data.** `privacy_get`. There is no push for a privacy change: a setting changed on the phone is discovered by re-reading, which is why `Ctrl-R` is on this screen at all.

**Gaps.** The write is the gap. The bridge has no route that writes any of it, so the daemon refuses `privacy_set` rather than pretending, and the screen shows the truth instead of a dead toggle. If a later bridge grows the route, the rows become editable and `field` is the name the reply used, not the label on screen. `about` is not one of these settings: the bridge's privacy answer has five fields and `about` is not among them, so the row would be invented.


### 10.25 Labels

**Purpose.** WhatsApp labels: create, rename, recolour, delete, apply.

**Regions.** Full screen: label list left, 24 columns, colour swatch and chat count per row; the chats carrying the selected label on the right.

**A label is a chat flag.** It belongs to chats, never to messages: `label_add` takes a `chat_jid`, and there is no message route here. A chat carries any number of labels, so the row in the chat list shows at most two chips and then `+2`, and the full set is on this screen.

**`label_changed` carries the whole set.** It is a replacement, not a delta: the screen swaps its list for the one in the push. A label that has vanished from it leaves every chat row and every filter, and if it was the label being filtered on, the view returns to all chats with `that label was deleted` once in the status bar. A client that merges instead of replacing keeps showing a label nobody can remove.

**The non-business note is there before the first attempt.** WhatsApp may refuse labels on an account that is not a business account, and the daemon cannot know that until it asks. So the note sits under the empty state from the start rather than appearing after a failure, and a refusal says `whatsapp refused the label` with the bridge's sentence under it, which is the only place the reason will be.

**States.** No labels (`no labels yet` / `n to create one`, plus a note that WhatsApp may refuse labels on a non-business account), empty label (`no chats with this label`), create failed (`whatsapp refused the label`), rename failed, delete confirm (`deleting a label doesn't delete the chats`), apply failed (toast, the chat's row reverts).

**Keys.** `n` new, `r` rename, `c` colour (a numbered palette; the number is what is sent), `Delete` delete (confirm), `Enter` open the label as a filtered chat list, `j/k`, `Esc`.

**Data.** `labels_list` for the set, `label_create {name, color}`, `label_rename {label_id, name, color}`, `label_delete {label_id}`, `label_add {chat_jid, label_id}`, `label_remove {chat_jid, label_id}`. `color` is a **number**, not a name and not a hex: the daemon parses it and refuses anything else with `a label's colour is a number, not "teal"`, and the bridge decides which numbers exist, so a number it does not know comes back as a refusal rather than a silently wrong colour. The screen draws the swatches and sends the number under each.

### 10.26 Starred and archived

**Purpose.** The two saved views: what is starred, and what is archived.

**Starred.** A view, not a screen: `Ctrl-K` then `starred`, or the `+` chip in the chat list. Messages starred on this device, newest first, grouped by chat, each row opening its chat at that message. Empty: `nothing starred yet`. The subtitle always says `starred on this device`, because the session never exposes a readable star set: the bridge passes a star on to the phone and never lists one (12.2, answered). A subtitle that changed with a condition that can never be true is a subtitle that will read as a bug.

**Starred truncates out loud.** `starred_list {limit}` answers the newest `limit` messages and no more, so the view says `newest 200 of 3,412 starred` in its subtitle whenever it is showing less than everything. The same rule as 10.31, for the same reason: a list that stops early without saying so reads as a list that is complete.

**Archived.** A filter in the chat list (`+` chip, or `a` to archive the selected chat). Archived chats are hidden from All, shown under Archived, and unarchiving returns them. This is real app state, shared with the phone.

**States.** Empty (`nothing starred yet · s on a message to star it`, `nothing archived`), error (`couldn't load starred · Ctrl-R to retry`), and a starred message that was deleted on the phone (`that message is gone`, and the row drops out).

**Keys.** `Enter` opens the chat at that message, `s` unstars the selected row (the same key as the thread), `j/k`, `Esc`. The archived view is the chat list's own keys (8.3).

**Data.** `starred_list {limit}` for the starred view, `star {chat_jid, message_id, on}` to change one, and `archive {chat_jid, on}` for the archive filter, which writes through app-state sync so the phone agrees. There is no archived list command: `chats_list {archived: true}` is the same call the chat list makes.
### 10.27 Diagnostics

**Purpose.** The one screen that has to work when something else does not. Read-only, and it ends with the one action that helps.

`Ctrl-L`. One screen, read-only, for when something is wrong. Sections: session (sidecar state, paired JID, last event time, reconnects since start), backend (version, socket path, store size, media cache size, queue depth), UI (frame time p50 and p99, resident memory, decoded images held, LRU entries), and the last 20 errors with their times. `Ctrl-R` reconnects the session, `Ctrl-Shift-R` restarts the backend, `y` copies everything as text for a bug report.

**A count that could not be read says so.** `daemon_status` answers its message and chat counts as `null` when the store will not answer, and `storage_info` answers an error instead. Both are the same rule seen from two sides: a `0` on this screen reads as a daemon with no history, which is a different and much scarier thing than a daemon that could not count. Draw `unknown` for a `null`, and the error where the numbers were for a failure. Never draw `0`.

**The log is part of the answer.** The daemon writes to `joney.log` in the config home, one megabyte with one rotated copy, and `daemon_status` reports the path. The last errors on this screen are the tail of that file: show the path beside them, so the user can send the whole file rather than the twenty lines that fit. When the file is not there, say `no log yet · it appears after the first warning`, not an empty box.

**Data.** `diagnostics`, which answers the bridge's own counters (`GET /metrics` and `GET /app/metrics`) and names any half this bridge does not serve; `daemon_status` and `storage_info` for this side's own numbers.

**States.** Loading (`reading the bridge…`), bridge unreachable (`the bridge is not running · joney doctor says why`), a half that answered (`the bridge answered, the phone did not`), with the two halves on separate rows so the user can see which one failed, and a count it could not read (`unknown`, never `0`).

**Gaps.** The bridge's media limits (`/app/info`: `max_file_size`, `max_video_size`, `max_image_size`) are not on the wire today. The protocol defines a `BridgeCaps` type for them and no command returns it, so the four screens that need a limit - the composer, the pickers, voice notes and the file browser - work from a configured default and the bridge's own refusal is the authority. **The field is specified here and the daemon is being built to it:** `daemon_status` answers `caps`, a typed `Option<BridgeCaps>`, absent when the bridge has not answered. The daemon already fetches `/app/info` at startup and prints the limits, so this is caching what it has and putting it on a reply it already sends, not a new command. A screen reads its limit from `caps` when it is there and says nothing about a limit when it is not: absent means not known yet, never zero, the same rule as the counts above.

### 10.28 Keyboard help

**Purpose.** Every key in one table, for the person who has forgotten one.

**States.** None. This screen reads a static table: nothing to load, nothing to fail, nothing that can go stale. It is the one screen in the app that looks the same offline.

`?`. An overlay listing every binding for the current context, generated from the same table the dispatcher uses, so it cannot go stale. Two columns, grouped by context, current pane's group first. `Esc` closes.

That table is section 8: the overlay renders it, so a key added there appears here without a second edit. The consequence is the rule: a key a screen hands out in its own **Keys.** line must be in section 8 as well, or the help screen will never show it. A binding that exists only in a screen is a binding the user has to remember.

### 10.29 Scheduled sends

**Purpose.** Write a message now, send it later, and be told when it did not go.

**Regions.** The composer grows a clock affordance that opens a small date and time field over the
composer, defaulting to one hour from now, with the timezone shown. `Ctrl-B` opens it, and it is in the §8.2
table for that reason: a key that only a screen knows is a key the help screen never shows. A scheduled message is not a
message: it does not appear in the thread until it fires, because until then there is nothing in the
conversation to draw. What the chat shows instead is a line in the header area - `⏱ 2 scheduled` -
and the Scheduled view lists them.

**Data.** `schedule_send{chat_jid, text, at, timezone, reply_to?, mentions?}` answers a schedule id. It carries everything the composer has, including the message it answers and the people it mentions, so a scheduled reply goes out as a reply rather than as a new message. `schedules_list{status?}`
answers the rows: id, chat, text, when, status, last error, and the recurrence - `recurrence`
(`daily`, `weekly` or `monthly`, empty for a single send), `timezone`, `weekdays` (0 = Sunday),
`day_of_month`, `end_at`, `occurrence_limit`, `occurrence_count`. A row that repeats has to say so:
"every Mon, Wed, Fri at 09:00, 3 of 10 sent, ends 31 Jan" is the row; "09:00" alone is the same row
lying about it, and the person finds out by receiving the message again. `schedule_change{schedule_id, action}` pauses, resumes or cancels one.

**A repeat can be read, not written.** `Schedule` carries the whole recurrence vocabulary - `recurrence` (`daily`, `weekly` or `monthly`, empty for a one-shot), `timezone`, `weekdays` (0 = Sunday), `day_of_month`, `end_at`, `occurrence_limit` and `occurrence_count` - and `schedule_send` sets none of it. This build creates a one-shot send at a time in a zone; a row that repeats is one the phone created. The row still has to draw it properly, because a repeat read back as a single time is the row lying about itself.

For a recurring row, show `next_run_at` and not `scheduled_at`: the first is when it will go next, the second is when the series started. A series that has run its `occurrence_limit` is finished even if `status` still says active, because the bridge has not caught up yet.

**States.**

| State | Shows |
|---|---|
| none | nothing: no header line, no affordance beyond the composer icon |
| pending | `⏱ 2 scheduled`, the earliest one's time |
| failed | the failure line below, and the row keeps its error |
| repeating | `every Mon, Wed, Fri at 09:00` and `3 of 10 sent`, and `ends 31 Jan` when there is an end |
| empty list | no timer is running, because the daemon only watches while something is pending |

**The failure line.** A send that fires arrives as an ordinary message, so the chat shows it with no
help from this side. A send that fails arrives as nothing at all: the only place it exists is the
schedule list. So the daemon writes one local `System` line into the chat it was meant for -
"a scheduled message failed to send: <reason>" - and the row keeps the error. The interface draws that
line like any other system line and must not treat it as a message from anyone.

**What the interface needs.** Read `schedules_list` when the Scheduled view opens and when the daemon
says it changed; never render a scheduled message in the thread before it fires; never poll the bridge
itself - the daemon does that, every five minutes, and only while at least one schedule is pending.
There is no bridge event for a schedule (`webhook_events.go` has 27 names and none is about them),
which is why the failure is found by asking rather than announced.

### 10.30 Devices

**Purpose.** The slots this bridge serves, and the admin each one carries: pairing, the webhook its
events are posted to, and the proxy it goes out through.

**Regions.** Settings → Devices, and the account section of the rail. No key of its own: §8's list is
full for the letters and forbids `Ctrl-D` outside lists, so this screen is reached by navigation.
Left: the slot list - id, status, phone.
Right: the selected slot's detail, in four groups: pairing, webhook, proxy, danger.

**Data, and what each group shows.**

| Group | Commands | Shows |
|---|---|---|
| slots | `account_list`, `device_get`, `device_remove` | id, status, paired phone; remove asks for the id typed back |
| pairing | `account_login_qr`, `account_login_code`, `account_reconnect`, `account_logout` | QR or code, the reconnect state |
| passkey | `device_passkey`, `device_passkey_response`, `device_passkey_confirm` | the challenge status, the code to type on the phone |
| webhook | `device_webhook`, `device_webhook_patch` | url, whether a secret is set, the subscribed events. The patch takes the bridge's own names - `webhook_url`, `webhook_secret`, `webhook_events`, `webhook_insecure_skip_verify`, `webhook_headers` - and `webhook_events` is **one comma-separated string** on the bridge: send a list of names and the daemon joins it, send anything else and it says what the field wants |
| proxy | `device_proxy`, `device_proxy_set`, `device_proxy_check` | the url, a check button, and the result |

**What the interface needs.**

- **The two pairing commands do not go to the same place.** `account_login_qr` ignores `device_id` and asks the session host, because a sidecar has exactly one session and the slot is the bridge's idea; `account_login_code` passes the slot through to the bridge. On a bridge host the QR pairs the session, not the row the user picked, and the screen must not claim the QR belongs to the selected slot.
- The passkey answer is the bridge's own object: `status`, `challenge`, `code`, `skip_handoff_ux`.
  The screen shows the status and the code and does not try to answer a WebAuthn assertion itself -
  that is the browser handoff's job, and a terminal cannot produce one.
- Webhook credentials are write-only on every management route. The screen shows `webhook_secret_set`
  as a boolean and never expects the secret back.
- A webhook patch carries only the fields that changed; sending the whole object would clear a secret
  the screen never had.
- `device_proxy_set` with an empty url puts the device back on the bridge's own proxy. Empty is a
  value here, not "unset", so the field must be allowed to be empty and the button must say so.
- `device_proxy_check` with no url checks the one the device has; with a url it checks that one first.
- Removing a device unlinks the phone. It is the one destructive control on this screen and needs the
  same confirm-and-type-the-id treatment as deleting a chat.

**Telling the states apart.** Four of these look alike from a distance and send the user to different places.

- **A slot that is not linked, and a slot whose phone is offline, are different.** `GET /devices/{id}/login` answers 404 when the slot is not there at all and 403 when it is there and not logged in. 404 means the list is stale: re-read it, because the slot was removed somewhere else. 403 means the slot is real and wants pairing: that is a state, not an error.
- **The QR expires.** The code is good for about a minute. The screen counts it down (`expires in 42s`), and when it runs out it says so and stops showing a dead code. Nothing refreshes it behind the user's back: a QR that changes while it is being scanned is worse than one that expired.
- **A successful remove takes the row with it.** The daemon re-reads the slots after `device_remove`, so the row leaves without a manual refresh. A device that was removed and stays on the screen is a device the user will try to remove again.
- **Every row here comes from the bridge.** When the bridge is unreachable the screen is not empty and not an error toast: it says the bridge is not running once, in place of the rows, and `Ctrl-R` re-reads when it is back.

**States.** Loading (`reading the slots…`), no slots (`no devices`), not linked (`not linked · pair from the pairing group`), code expired (`code expired · pair again`), bridge unreachable (`the bridge is not running`, in place of every row). A refused command keeps its row and shows the bridge's sentence under it; removing a slot is a confirmation, not a state.

**Gaps.** This screen administers slots that already exist; nothing here creates one. The bridge client can create a slot (`POST /devices`, which takes a `device_id` and returns an empty slot for a phone to be linked to) and no command exposes that call, deliberately: `account_login_qr` pairs the daemon's one session host and ignores `device_id`, so a slot created here would have nothing able to pair it. A command that made the screen look complete while the flow behind it could not work would be worse than an empty state that tells the truth, so the empty state says `no devices` and offers nothing. **A second account is therefore not possible in this app**, and that is a real gap against WhatsApp Web rather than a deliberate exclusion - Web has an account switcher. What it needs is a session host that can speak to a specific slot: a daemon change, not a route, so a create command on its own would not get there (12.2).

### 10.31 Lists that are not chats

**Purpose.** Groups, channels, labels and stars are four lists the rail needs and none of them is the
chat list.

**Data.** `groups_list` (the groups this account is in), `newsletters_list` (channels followed or
owned), `labels_list`, `starred_list{limit}`, `blocklist_list`.

**What each shows.** Groups: name, member count, last activity, mute. Channels: name, subscribers,
last post, mute. Labels: the colour dot and the count. Starred: the messages themselves, grouped by
chat, each opening at its position. Blocked: the number, and unblocking is `block{jid, on: false}`.

**What the interface needs.** These are sections in the rail, not filters on the chat list: a group is
also a chat, so opening one from Groups goes to the same conversation screen. Starred is the one that is a query rather than a place: it has no rail row of its own in the default layout, and `Ctrl-K` then `starred` opens it as an overlay.

**States.** Empty per section (`no groups`, `no channels`, `no labels`, `nothing starred`, `nobody blocked`), loading per section, and error per section: one section failing never empties the others, because each is its own command and its own list. A section that failed shows `couldn't load groups · Ctrl-R to retry` in its own space, not a toast over the whole rail.

**One row, two places.** A label row here and a label row in 10.25 open the same filtered chat list, and a group row here opens the same conversation as its chat row. Nothing in this section is a second kind of thing: it is a different way into the ones the app already has.

**Starred is a query, so it says when it truncated.** `starred_list {limit}` answers the newest `limit` messages, and the subtitle says `newest 200 of 3,412` rather than letting a person believe they have seen everything they starred.

### 10.32 Cache, storage and what the bridge thinks of itself

**Purpose.** The three read-only screens that answer "is this thing healthy".

**Data.** `daemon_status`, `hello {protocol}`, `storage_info`, `clear_cache {what}`, `diagnostics`. Only `clear_cache` takes a field, and it takes a kind rather than a flag: `media`, `avatars`, `decoded` or `all`.

**What each shows.**

- `daemon_status`: the daemon's own state, the store's path, the socket it is serving.
- `hello{protocol}`: the handshake answer, including whether the interface and the daemon speak the
  same protocol version. A mismatch is a banner, not a dialog.
- `storage_info`: bytes and counts for the store and the media cache, and `media_cache_bytes`, the
  cap the cache is kept under. Show them together - "412 MB of 512 MB" - because a cache that stops
  growing with no number beside it reads as broken.
- `clear_cache`: empties one cache. It is the only destructive one and needs a confirm.
- `diagnostics`: `GET /metrics` and `GET /app/metrics` from the bridge, and which of the two this
  bridge does not serve.

**Numbers that must not lie.** `storage_info` answers counts (messages, chats), the store's path and size, and the media cache's bytes and file count. If the count cannot be read, the command answers the `store` code with the reason and does not answer zeros: zeros look like an empty store, which is a lie about the user's own history, and it is the one lie this screen must never tell. The screen shows the error where the numbers were, with `Ctrl-R` to try again, and never draws `0` for a number it did not receive.

A clear names its kind in the confirmation and its size before it clears (`clear 412 MB of media?`), because "clear cache" with no number is a button nobody presses twice.

**What the interface needs.** `diagnostics` never fails: a bridge built without the operations routes
answers 404 on both, and the command answers `metrics: null`, `app_metrics: null` and a `missing` list
naming them. The screen shows the halves it has and says "this bridge does not serve metrics" for the
ones it does not. Do not treat that as an error state: it is the normal answer from a bridge built
without those routes, and it is the one screen that has to open when everything else is wrong.

**States.** Loading (`measuring…`), error (`couldn't read the store · Ctrl-R to retry`, with the numbers left out rather than zeroed), and after a clear one line in the status bar (`cleared 128 MiB`), not a toast, because the number is the whole message.

### 10.33 Every command added after the first draft

**Purpose.** An index of every command, and the screen each one belongs to.

The block in §2.2 is the surface. This is the same surface with what each command puts on the screen
and what the screen has to do to use it. The **Screen** column is where each command belongs: that section names the command and the fields it takes, and is the place to read before writing the call. A number with `+1` after it means a second screen uses the command as well.

| Command | What it shows | What the interface needs | Screen |
|---|---|---|---|
| `send_link` | a pasted link and its caption, as one message | the url comes from the composer's text; no preview is built here, so draw the link as a link | 10.7 |
| `send_contact` | a contact card: name and number | name is required, phone is optional - the phone picks one when it is absent | 10.7 |
| `send_location` | a pin with an optional label and address | there is no map in a terminal: take coordinates or a place name in a field, and show the label the bridge echoes | 10.7 |
| `schedule_send` | the scheduled-send flow | see 10.29: the reply is a schedule id, not a message, and nothing is drawn in the thread | 10.29 |
| `schedule_change` | pause, resume or cancel on one schedule | one command with an action; the row updates from the reply | 10.29 |
| `schedules_list` | the pending and failed schedules | see 10.29 | 10.29 |
| `chats_list` | the chat list, archived included or not | the first screen; `archived` decides whether archived chats sit in the list or behind the archive view | 10.4 |
| `chat_get` | one chat's row | for a chat opened by id - a deep link, a notification - before the list has it | 10.4 +1 |
| `load_around` | the page of messages around a timestamp | jump-to-date; the reply is a page that need not touch what the thread already holds | 10.5 +1 |
| `search_all` | messages matching a query across chats | results grouped by chat with a count each; `chats` caps how many chats are searched, so say when the cap was hit | 10.6 |
| `search_in_chat` | matches inside one chat | the in-conversation search; a result jumps to that message's position | 10.6 |
| `starred_list` | starred messages | grouped by chat, newest first; the limit is the reply's, so say when it truncated | 10.22 |
| `message_info` | ack, starred, edited_at and the message | the info panel; edits are a history - show the list, not just the last | 10.5 +1 |
| `message_pin` | pin or unpin one message | a pin bar in the conversation; the pinned set comes from the chat row, not from this reply | 10.5 +1 |
| `groups_list` | the groups this account is in | a rail section; a group row opens the same conversation as its chat row | 10.15 +1 |
| `group_create` | a new group | name plus a participant picker; the reply is the new group's id, so the screen can open it | 10.16 |
| `group_photo` | a new group photo | a file picker; the photo is a path on this machine | 10.16 |
| `group_export` | the member list as CSV | the reply is where the file was written: offer to reveal it, never render the CSV in the frame | 10.16 |
| `group_export_participants` | the member list built here instead of fetched | for a bridge that cannot serve the CSV; prefer `group_export` when it can | 10.15 |
| `group_info_from_link` | a preview of an invite before joining | show name, member count and inviter, then `group_join{link}`; never join on paste | 10.15 |
| `newsletters_list` | channels followed or owned | a rail section; owned channels carry the admin controls | 10.18 +1 |
| `channel_live_updates` | which channels have live updates available | a badge in the channel list - availability, not a subscription | 10.18 +1 |
| `channel_subscribe_live_updates` | live updates on for one channel | a toggle in channel info; the bridge does not remember it for us | 10.18 |
| `channel_unsubscribe_live_updates` | and off | the same toggle, the other way | 10.18 |
| `channel_message_updates` | posts since a server id | the incremental read behind live updates; `after` is the last server id drawn | 10.18 |
| `channel_download` | the file behind a post | the reply says where it landed; the same viewer as a message's media | 10.18 |
| `chat_clear` | empties a chat, keeps the row | destructive, needs a confirm; the chat stays in the list | 10.5 |
| `chat_delete` | removes a chat | destructive, needs a confirm; leave the conversation and return to the list | 10.5 |
| `draft_set` | the unsent text in a chat | call it on blur and on switching chats, not on every keystroke | 10.7 |
| `block` | block or unblock a person | contact info; a blocked person's messages still arrive and are marked | 10.1 +5 |
| `blocklist_list` | who is blocked | Settings; unblocking is `block{jid, on: false}` | 10.31 |
| `contact_check` | whether a number is on WhatsApp | the new-chat prompt; the answer is one boolean and no JID, so the daemon derives the JID from the digits | 10.4 |
| `business_profile` | a business account's profile | contact info, when the account is a business | 10.14 |
| `presence_set` | the account's own online state | Settings; turning it on stops the phone getting push notifications, so the copy has to say so | 10.22 |
| `profile_photo_remove` | takes the profile photo off | the profile screen; the photo becomes the initials fallback | 10.23 |
| `labels_list` | the labels and their colours | the rail's label section and the chips in the chat list | 10.31 |
| `status_list` | status posts | refused: no projection exists yet, so 10.20 reads the status chat itself (10.20) | 10.20 |
| `status_privacy` | who can see statuses | read-only: `privacy_set` refuses, so do not draw an editable control | 10.20 |
| `daemon_status` | the daemon's own state, store path, socket | diagnostics | 10.27 +2 |
| `hello` | the handshake and the protocol version | a version mismatch is a banner, not a dialog | 10.32 |
| `diagnostics` | the bridge's counters and what it does not serve | see 10.32: it never fails, and a missing half is a normal answer | 10.27 +3 |
| `storage_info` | bytes and counts for the store and media cache | Settings, storage section | 10.22 +2 |
| `clear_cache` | empties one cache | the only destructive control there; needs a confirm | 10.22 +2 |
| `community_link`, `community_unlink` | refused | do not draw them: the bridge only says whether a group belongs to a community | 10.17 |
| `device_get`, `device_remove` | one slot; removing it | see 10.30 | 10.30 |
| `device_passkey`, `device_passkey_response`, `device_passkey_confirm` | the pairing challenge and its handoff | see 10.30: the terminal shows the status and the code, never answers an assertion | 10.30 |
| `device_webhook`, `device_webhook_patch` | the webhook as it stands, and a partial change | see 10.30: credentials are write-only, a patch carries only what changed | 10.30 |
| `device_proxy`, `device_proxy_set`, `device_proxy_check` | the proxy, setting it, checking it | see 10.30: an empty url means the global proxy | 10.30 |

---

## 11. Build order

Four tiers. Tier 0 is the shortest path to a client that can be used for real messages, not a demo. Do not start a tier before the one below is finished and render-verified, because every later screen borrows the frame, the state vocabulary and the keymap from it.

### Tier 0: a client he can actually use

1. Frame and panes (section 5), palette (4.2), glyphs (4.3), status bar and banner (6).
2. Connect and pair: 10.1, 10.2 with QR and pairing code.
3. Chat list: 10.4 with All only, times, previews, sorting.
4. Conversation: 10.5 with text, date dividers, grouping, own-message ticks, scroll and `PageUp` older.
5. Composer: 10.7 with plain text, `Enter` send, `Ctrl-J` newline, optimistic send and reconcile.
6. Live updates: `MessageNew`, `Receipt`, `AccountState`, plus the offline and reconnecting banner.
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

**A counter satisfied by the appendix rather than the product is not coverage.** This document's own checkers reported `0 commands without a screen` for hours while `contact_check` had no screen at all: 10.33 lists every command, the checker counted the list as a home, and the number went green. A green count is only worth what its weakest home is worth, so read what satisfied it before believing it.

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
| `ChannelInfo.*` | channel info query for id, name, description, subscribers and verification; `muted` and `following` from the `newsletter_update` push (6.5). **`owned` and `picture_url` have no source at all** - the query carries neither, see 10.18's gap |
| `CommunityInfo.*` | parent group info plus child group list |
| `PrivacySettings.*` | `privacy_get` only. **Nothing writes them back**: `privacy_set` answers `unsupported` (3.2, 10.24) |
| `Profile.*` | own profile query |
| `StatusPost.*` | status send and delete results, kept locally |

### 12.2 Open questions for whoever builds the backend

These do not block the UI, but the UI assumes an answer:

1. Does app-state sync give us pinned, muted and unread per chat reliably on a fresh pairing, or only after the phone pushes it? The UI shows a dot instead of a count when the count is not yet known, and the sort falls back to `last_message_at` alone when pinned state is empty.
2. Does the sidecar surface a readable star flag, or do we keep stars local? The starred view's subtitle changes with the answer, and nothing else does.
3. On reconnect, how much is refetched: the whole chat list, or a delta? The UI assumes the whole list plus the open chat's last page.
4. Are receipt events reliable enough on a flaky link to drive ticks, or should the backend also reconcile own-message state after a reconnect?
5. Does the local search index cover history the user has never opened? If it does not, the search overlay must state its scope in messages indexed, not in chats searched.
6. Does the daemon grow a session host per slot? That is what a second account needs, and it is the one question here that costs more than a route.

**Answered since this was written**, because a spec that still asks is a spec that will be built
twice:

- 1. The backend keeps pinned, muted and unread itself and applies the phone's flags when app-state
  sync delivers them (`ChatFlagChanged`), so the UI draws from local state. The dot-instead-of-count
  rule still holds for a count that has not arrived yet.
- 2. Stars are local. The bridge never lists a starred set - it only passes a star on to the phone -
  so the starred view is joney's own, and its subtitle says so.
- 3. The whole chat list, then a catch-up per chat that moved while the line was down
  (`refresh_chats` then `history::catch_up`). Not a delta.
- 4. Partly. A receipt that arrives is applied, and a store write that fails marks the chat to be
  re-read from the phone on the next pass, so a lost tick repairs itself instead of waiting for
  somebody to open the chat.
- 5. Still open. The index covers what the store holds, which is what has been fetched, so the
  overlay still states its scope in messages indexed.
- 6. Not answered, and it is the only one left that is a change to the daemon rather than a fact
  to look up. A second account needs a session host per slot; `account_login_qr` pairs the one
  session and ignores `device_id`, so a create-slot command without that host would produce a slot
  nothing can pair (10.30, 3.2).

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

Four panes: rail, list, thread, info, with a status bar and a banner. One accent, no gradients, no emoji in chrome, 12-hour clock. One overlay at a time, one announcement per cause in the status bar, one banner for connection state, three toasts maximum. Keys are letters in lists and `Ctrl`-modified for anything global; `Esc` always goes back and `q` quits. Only what is on screen is rendered, decoded or fetched; media decodes at display size and is culled when it scrolls away; history loads only when asked for. Group admin, channels including creation, polls, profile and photo, privacy writes, presence and labels are all achievable and all specced. Where a linked device genuinely cannot do something, which is a short list in 3.2, the screen says so in one line instead of faking it.

### 12.5 What is only true of the test fixture

`crates/joney-daemon/tests/bridge.rs` stands in for the bridge in tests. It is faithful where it matters and wrong in a few named places, and these are the places a builder must not read as the shape of a live bridge.

- **Delete, star and unstar answer with a `results` field.** The live bridge answers `Results: nil` on those routes. The daemon never reads the body there, so nothing breaks; a client that started reading it would pass in tests and fail live.
- **`POST /devices` takes `device_id`.** There is no `name` field. A slot's login state comes from `GET /devices/{id}/login`: 404 when the slot is not there, 403 when it is there and not logged in.
- **`DELETE /devices/*` drops the slot.** The fixture did not do that until it was fixed, and the gap hid a real defect: the daemon kept a removed device in its list. Treat the fixture's slot behaviour as proven, not as documentation of the bridge.
- **The webhook events field is one comma-separated string,** not an array. `webhookFields` answers `webhook_url`, `webhook_secret_set`, `webhook_headers_set`, `webhook_events`, `webhook_insecure_skip_verify`.
- **The fixture is always reachable.** It cannot produce `bridge_unavailable` or `timeout`; those are tested by pointing the client at a closed port and at a server that does not answer.
