# Coverage against WhatsApp Web

1 January 2027, against `e08983d`. This is a reading of the code, not a run: nothing
here has been exercised against a real phone.

How to read the proof column: every row was settled against the code today, with the
command, the line or the route that proves it. The "WhatsApp Web" column is my
recollection of what WhatsApp offers, and nobody has checked it against WhatsApp's
own documentation, so a row is a statement about joney first and about WhatsApp
second.

## How the bridge surface was read

`joney-bridge/src/client.rs` contains every route joney calls on the bridge: 110
route literals, from `/app/info` to `/user/unblock`, extracted today and listed
below. That list is the proof for every "no bridge route" row in this table.

A route that is not in that list is a limitation of the bridge host: the daemon
cannot ask for it. It is not automatically a limitation of the product, because the
sidecar host speaks whatsmeow directly and may be able to do what the bridge cannot.
Whether it can is a separate question that needs whatsmeow's own API, which I have
not read, and no row here claims it.

The routes, for reference: `/app/info`, `/chats`, `/chat/{}/messages`,
`/chat/{}/history`, `/chat/{}/read`, `/chat/{}/pin`, `/chat/{}/mute`,
`/chat/{}/archive`, `/chat/{}/disappearing`, `/chat/{}/delete`, `/chat/{}/label`,
`/labels`, `/labels/{}`, `/devices`, `/devices/{}`, `/devices/{}/login`,
`/devices/{}/login/code`, `/devices/{}/logout`, `/devices/{}/reconnect`,
`/devices/{}/status`, `/send/message`, `/send/{field}`, `/send/poll`,
`/send/presence`, `/send/chat-presence`, `/message/{}/read`, `/message/{}/played`,
`/message/{}/reaction`, `/message/{}/update`, `/message/{}/revoke`,
`/message/{}/star`, `/message/{}/unstar`, `/message/{}/forward`,
`/message/{}/poll-vote`, `/message/{}/download`, `/message/{}/delete`,
`/user/info`, `/user/check`, `/user/avatar`, `/user/about`, `/user/pushname`,
`/user/block`, `/user/unblock`, `/user/business-profile`, `/user/my/contacts`,
`/user/my/privacy`, `/user/my/blocklist`, `/user/presence/subscribe`,
`/group`, `/group/info`, `/group/name`, `/group/topic`, `/group/photo`,
`/group/locked`, `/group/announce`, `/group/member-add-mode`,
`/group/join-approval`, `/group/invite-link`, `/group/join-with-link`,
`/group/leave`, `/group/participants`, `/group/participants/promote`,
`/group/participants/demote`, `/group/participants/remove`,
`/group/participant-requests`, `/group/participant-requests/approve`,
`/group/participant-requests/reject`, `/newsletter/create`, `/newsletter/info`,
`/newsletter/follow`, `/newsletter/unfollow`, `/newsletter/mute`,
`/newsletter/unmute`, `/newsletter/messages`, `/newsletter/directory`, `/health`.

The UI half is not in this table. The interface is being built separately, so a
"built" row means the daemon has a handler for that command and calls the route or
the store function named in the proof - not that a screen draws it, and not that the
bridge answers as expected.

That ceiling is worth saying plainly: no WhatsApp account has ever been paired to
this repository, so not one of these rows has been exercised against a real phone.
"Built" here means the wiring exists and reads correctly, and the first live session
is what will turn these rows into facts. Where a row is weaker than that, it says so
- search is a full scan, privacy is read but not written, message info has no
per-recipient receipts.

## Chats and messages

The proof column names the command arm in `crates/joney-daemon/src/commands.rs` rather than a
line number. It used to give line numbers, and on 1 January every one of them had drifted - a
reader following the one for "pair with a QR" landed on the calls refusal, four arms above
pairing. A name does not drift: grep it. A row marked **built** is a command that answers with
real data; **partly** and **missing** name what is not there.

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Chat list, from the local store | yes | built | `Command::ChatsList`, `Command::ChatsList`; `store::chats` | code |
| One chat's row | yes | built | `ChatGet`, `Command::ChatGet` | code |
| A window of messages, newest first | yes | built | `LoadMessages`, `Command::LoadMessages` | code |
| Older history from the phone | yes | built | `Command::LoadOlder`; `history::ask_phone` | code |
| Jump to a date | yes | built | `LoadAround`, `Command::LoadAround` | code |
| Send text | yes | built | `SendText`, `Command::SendText` | code |
| Reply, and mentions | yes | built | `reply_to` and `mentions` on `SendText`, `:147` | code |
| Edit a sent message | yes | built | `Edit`, `Command::Edit` | code |
| Delete for everyone | yes | built | `Revoke`, `Command::Revoke` | code |
| Delete for me | yes | built | `DeleteLocal`, `Command::DeleteLocal` | code |
| Forward | yes | built | `Forward`, `Command::Forward` | code |
| Star | yes | built | `Star`, `Command::Star`; `Command::StarredList` | code |
| Search inside a chat | yes | **built, but a full scan** | `SearchInChat`, `Command::SearchInChat`; `store::search` reads every message in the chat under the store lock (see `docs/open-findings.md`) | code |
| Search across chats | yes | **built, but a full scan** | `SearchAll`, `Command::SearchAll`; the same `store::search` with no chat filter | code |
| Pin a chat | yes | built | `Pin`, `Command::Pin` | code |
| Mute a chat | yes | built | `Mute`, `Command::Mute`, nearest of 8h/week/always | code |
| Archive a chat | yes | built | `Archive`, `Command::Archive` | code |
| Disappearing messages per chat | yes | built | `Disappearing`, `Command::Disappearing` | code |
| Drafts | yes | built | `DraftSet`, `Command::DraftSet` | code |
| Clear a chat's history | yes | built | `ChatClear`, `Command::ChatClear` | code |
| Delete a chat | yes | built | `ChatDelete`, `Command::ChatDelete` | code |
| Mark read, mark unread | yes | built | `Command::MarkRead`, `Command::MarkUnread` | code |
| Unread counts and previews | yes | built | `history::landed`, `link.rs` preview and unread writes | code |
| Pin a message inside a chat | yes | **missing, no bridge route** | the route list has `/chat/{}/pin` (pinning a chat) and nothing that pins a message | code |
| Keep a message when it would disappear ("keep in chat") | yes | **missing, no bridge route** | no route touches a disappearing message's retention; `/chat/{}/disappearing` only sets the timer | code |
| Broadcast lists | yes | **missing, no bridge route** | no broadcast route anywhere in the list | code |
| Location, live location, contact card | yes | **missing, no bridge route** | `/send/{field}` takes the media kinds only (`image`, `video`, `audio`, `file`, `sticker`), and `models.rs:162` says the REST view carries no location | code |
| Message info: delivery and read receipts | yes | **partly** | `MessageInfo` (`Command::MessageInfo`) answers from the store - the row's ack, its star, its edits - and never asks the bridge, because there is nothing to ask: the bridge's routes have no per-message info endpoint, only actions on a message (`revoke`, `react`, `pin`, `star` and the rest). A per-recipient list is not available from anything joney can call | code |
| Chat wallpaper, theme, density | yes | not here | interface work; no daemon question | code |

## Media

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Send image, video, gif, audio, voice, sticker, document | yes | built | `SendMedia`, `Command::SendMedia`; kinds mapped in `joney-bridge/src/host.rs:140-157` | code |
| Voice note (push to talk) | yes | built | `voice_note` on `SendMedia`, `:202` | code |
| Caption and reply on a file | yes | built | `caption`, `reply_to` on `SendMedia` | code |
| Send view-once | yes | built | `view_once` on `SendMedia` | code |
| Download media on demand | yes | built | `DownloadMedia`, `Command::DownloadMedia`; streamed to disk through `fetch_to_file` | code |
| Receive view-once media | yes | built | `models.rs:422` carries `view_once`, and `link.rs:917` maps it onto the media it stores | code |
| Sticker packs, browse and add | yes | **missing, no bridge route** | a sticker can be sent (`/send/{field}` with `sticker`); no route browses or adds a pack | code |
| Media tiles in the thread | yes | not here | interface work; the daemon decodes nothing for the screen | code |

## Groups and communities

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Group info | yes | built | `GroupInfo`, `Command::GroupInfo` | code |
| Participant list | yes | built | `GroupParticipants`, `Command::GroupParticipants` | code |
| Create a group | yes | built | `GroupCreate`, `Command::GroupCreate` | code |
| Add, remove, promote, demote | yes | built | `Command::GroupAdd`, `Command::GroupRemove`, `Command::GroupPromote`, `Command::GroupDemote` | code |
| Invite link, revoke it, join by link | yes | built | `Command::GroupInvite`, `Command::GroupRevokeInvite`, `Command::GroupJoin` | code |
| Leave a group | yes | built | `GroupLeave`, `Command::GroupLeave` | code |
| Join requests, approve and reject | yes | built | `Command::GroupRequests`, `Command::GroupRequest` | code |
| Group name, topic, photo, locked, announce, member-add mode, join approval, disappearing | yes | built | `Command::GroupSet`, one arm over `GroupField`: Name, Topic, Photo, Locked, Announce, MemberAddMode, JoinApproval, Disappearing. **Corrected on 1 January:** this row named `GroupLeave`, `GroupAdd`, `GroupRemove`, `GroupPromote` - five arms that do not set a setting. | code |
| Group photo | yes | built | `GroupPhoto`, `Command::GroupPhoto` | code |
| Export the participant list | no (it is joney's) | built | `GroupExportParticipants`, `Command::GroupExportParticipants` | code |
| History for a newly added member | yes | **missing, no bridge route** | `/group/participants` takes participants and `send_invite`; there is no history flag | code |
| Communities: read one | yes | **unsupported** | `Command::CommunityInfo`, `Command::CommunityLink`, `Command::CommunityUnlink`, the bridge cannot list a community | code |
| Communities: create or administer | yes | **unsupported** | same arm; also not given to a linked device (spec 3.2) | code |

## Status, channels, labels

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Post a text status, with background and font | yes | built | `SendStatus`, `Command::SendStatus` | code |
| Post an image or video status with a caption | yes | built | `SendStatus`, `Command::SendStatus` | code |
| Delete a status | yes | built | `DeleteStatus`, `Command::DeleteStatus` | code |
| See other people's statuses | yes | **missing, and buildable** | **Inferred, not captured:** the posts arrive as messages on the `status@broadcast` chat, because the bridge has a setting to ignore their media (`WHATSAPP_IGNORE_STATUS_MEDIA`) and another that skips them when auto-marking read - both of which exist because they arrive - and `ChatKind::Status` already exists for that chat, so what arrives is stored. Nothing projects them as statuses: `status_list` refuses, and now says that instead of saying the platform hides them. The proof is one captured status message in the store; until then this row is an inference from the bridge's own settings | inferred |
| Status privacy | yes | **partly** | not a status list at all: who may see yours is one of the privacy settings, and `PrivacyGet` (`Command::ProfileGet`) answers them read-only. `status_privacy` refuses with its own sentence now, and could be answered from `privacy_get` once that payload is mapped | code |
| Channel info, create, follow, mute, messages, directory | yes | built | `Command::ChannelInfo`, `ChannelCreate`, `ChannelFollow`, `ChannelMute`, `ChannelMessages`, `ChannelDirectory` | code |
| Change a channel's name or description | yes | **unsupported, by bridge** | `Command::ChannelUpdate` answers `ErrorCode::Unsupported` in one sentence, and the bridge has no route that changes a channel's name or description. **Corrected on 1 January:** this row cited `Command::PresenceSubscribe`, an arm with nothing to do with channels. | code |
| Labels: list, create, rename, delete, add to chat, remove | yes (Business) | built | `Command::LabelsList` answers from the store, which `link::refresh_labels` fills at connect and on every `LabelEdit`; `Command::LabelCreate`, `LabelRename` and `LabelDelete` go to the bridge and refresh it; `Command::LabelAdd` and `LabelRemove` change one chat's set through `label()`. **Corrected on 1 January:** this row named `Command::Disappearing` and left out list, rename and delete. | code |

## Polls, reactions, presence

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Create a poll | yes | built | `Command::SendPoll`, which refuses fewer than two options before it queues anything. **Corrected on 1 January:** this row named `Command::GroupJoin`, the arm above it. | code |
| Vote, and withdraw a vote | yes | built | `PollVote`, `Command::PollVote` | code |
| Poll results as they arrive | yes | built | a vote from the wire goes through `link.rs:747-775`, `store.rs:1366` recounts every option and fills `my_votes`, and `PollChanged` carries the whole poll; a vote that arrives before the options are known takes them from its own payload (`link.rs:755-762`), and one taken back is recounted as an empty pick | code |
| React and unreact | yes | built | `Command::React`, `Command::Unreact` | code |
| Typing indicator | yes | built | `Typing`, `Command::Typing` | code |
| Voice note played | yes | built | `MarkPlayed`, `Command::MarkPlayed` | code |
| Presence subscription | yes | built | `PresenceSubscribe`, `Command::PresenceSubscribe` | code |
| Being seen online (a setting) | yes | built | `[client] presence`, sent by `link::settle` | code |

## Account, profile, privacy, blocking

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Pair with a QR | yes | built | `AccountLoginQr`, `Command::AccountLoginQr`; drawn in the terminal | code |
| Pair with a code | yes | built | `AccountLoginCode`, `Command::AccountLoginCode` | code |
| List device slots | yes | built | `AccountList`, `Command::AccountList` | code |
| Log out a device, reconnect | yes | built | `Command::AccountLogout`, `Command::AccountReconnect` | code |
| Read the profile | yes | built | `ProfileGet`, `Command::ProfileGet` | code |
| Change name, about, push name | yes | built | `ProfileSet`, `Command::ProfileSet` | code |
| Read privacy settings | yes | **partly** | `PrivacyGet` (`Command::ProfileGet`) answers five settings from `GET /user/my/privacy` with `writable: false`, and `privacy_set` refuses because the bridge can only read them. `about` comes back empty because the client's model has no field for it (`models.rs:256-264`) - **not** because the bridge is known to leave it out; that claim was in a comment and nothing supports it, so a field the bridge may well send is dropped silently | inferred |
| Change privacy settings | yes | **unsupported, by bridge** | `Command::PrivacySet`; the sidecar can, the bridge cannot | code |
| Blocklist, block and unblock | yes | built | `Command::BlocklistList` reads `GET /blocklist` and keeps only the entries still `active`; `Command::Block { jid, on }` blocks or unblocks through the same arm. **Corrected on 1 January:** the row named a `Block` that was not on the line it cited and did not say where unblock lives. | code |
| Business profile | yes | built | `BusinessProfile`, `Command::BusinessProfile` | code |
| Catalog, products, orders | yes (Business) | **missing, no bridge route** | no catalog or product route in the list | code |
| Contacts: list, info, check a number | yes | built, with one default to fix | `Command::ContactCheck` asks the bridge; `ContactList` and `ContactInfo` answer from the address book on a sidecar session, and `ContactList` turns a failed read into an empty list - see `docs/plan-zero-means-unknown.md` | code |
| Profile photos | yes | built | `Avatar`, `Command::Avatar`, cached | code |
| Linked devices other than joney | yes | **bridge limitation** | `/devices` is the bridge's own slots (`client.rs:277`), not the phone's linked devices; there is no route for those | code |

## Calls

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Start, answer, reject, hang up | yes | **unsupported, declared** | `Command::CallStart` answers `ErrorCode::Unsupported` with `CALLS_NOT_BUILT`: a real call needs the call signalling and an SRTP/DTLS media path, neither of which the bridge has. **Corrected on 1 January:** this row cited `Command::StorageInfo`. | code |
| Call state for a call screen | yes | **unsupported, declared** | `Command::CallState` | code |
| Receive an incoming call event | yes | built, when the bridge sends them | the webhook carries `call.offer`, `call.accept`, `call.reject` and `call.terminate` (the bridge's own `docs/webhook-payload.md:34-37`), `joney-bridge/src/events.rs:264-267` maps all four, and `link.rs:633-644` turns them into `CallOffer` and `CallState`. They arrive only if the bridge was started with those events in `WHATSAPP_WEBHOOK_EVENTS`, which is the operator's setting rather than joney's | code |

## The daemon's own surface (not WhatsApp's)

| Feature | joney | Proof |
| --- | --- | --- |
| Protocol handshake | built | `Hello`, `Command::Hello` |
| Event subscription | built | `Subscribe`, `Command::Subscribe` |
| Daemon health and diagnostics | yes | built | `Command::DaemonStatus`: version, bridge url and whether it is reachable and its version, the socket path, accounts, stored message and chat counts, websocket state with reconnects, the last frame and events since start. Not the log path and not the session name - an earlier draft of this row claimed both without opening the arm. | code |
| Storage figures and cache clearing | yes | built | `Command::StorageInfo` refuses when the store will not answer rather than reporting two zeros - the precedent the rest of `docs/plan-zero-means-unknown.md` follows; `Command::ClearCache` deletes only files joney wrote itself | code |

## What this table says about what is next

Three kinds of row are left, and they need different answers.

1. **Blocked by the bridge, not by joney.** Every "no bridge route" row above is in
   this group: pinning a message inside a chat, keep-in-chat, broadcast lists,
   location and live location and contact cards, sticker packs, catalogs and orders,
   group history for a newly added member. None of them can be built against the
   bridge host as it stands. Two of them are worth a sidecar question rather than a
   build: pinning a message and keep-in-chat are cheap in whatsmeow if it exposes
   them, and group history is a flag on the add call that whatsmeow also has. The
   other five need an upstream route that does not exist yet, which makes them a
   conversation with the bridge rather than a night of work.

   One more, `list_chats` aside: nothing in the daemon lists the phone's other
   linked devices. `/devices` is the bridge's own slots, so "see my other linked
   devices and log one out" is a bridge limitation too, and a sidecar question
   second.

2. **Unsupported because the platform will not.** Other people's statuses, status
   privacy, communities, and the call surface. These stay declared with a sentence
   rather than be attempted; the sentence is already in `commands.rs`.

3. **Partly, because one half is missing.** Privacy is read but not written (the
   bridge has `/user/my/privacy` for reading and nothing for writing). Message info
   has the local ack, edits and star but no per-recipient delivery or read list.
   Polls have votes but no computed tally in the protocol.

What is left for joney itself, rather than for the bridge, is small: nothing in this
table is missing from the daemon that the bridge can already answer.

## Since this table was written

The rows below cover what changed on 1 January, so the table above keeps the shape it had when
it was made and the changes are visible as changes.

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Channel counters: views, reactions, forwards on a post | yes | **missing, and buildable** | the bridge has `GET /newsletter/message-updates` and the `live-updates` subscription (`docs/webhook-payload.md` in the bridge, and its route table), and `client.rs` has neither. Planned in `docs/plan-channel-counters.md`: poll when a channel is open | code |
| Channel events: a post, a join, a leave, a mute | yes | **partly** | `Event::NewsletterUpdate { jid, kind }`, with `NewsletterKind` in the protocol crate, emitted from `link.rs:613-616`. The bridge forwards only `newsletter_id` (`joney-bridge/src/events.rs:252-262`), so the name and description on a join, the role on a leave, the mute state on a mute change and the posts on a message are dropped before joney sees them | code |
| A message that could not be decrypted | yes | **built, sidecar only** | `sidecar/session.go` `emitUndecryptable` sends an `undecryptable` frame with whatsmeow's `IsUnavailable`, `Frame::Undecryptable` parses it, `SessionEvent::Unreadable` carries it and `session_link.rs` turns it into a warning notice naming the chat. The bridge path has no equivalent: GOWA's webhook has no such event | code |
| Revoke and edit on the sidecar path | yes | **missing** | a revoke or an edit arrives as an `events.Message` carrying a `ProtocolMessage` or an `EditedMessage`, and becomes a blank message frame today. Planned in `docs/plan-revoke-and-signals.md`, with the checks to make in the pinned whatsmeow first | code |
| Message info and privacy reads | yes | partly | **Re-read on 1 January, both confirmed partly, one reason corrected.** Message info is store-only because the bridge has no per-message info route - that is honest. Privacy's missing `about` was explained as the bridge leaving it out, which the client's own model cannot support: a field it does not name is dropped without a word. The row is marked inferred for that reason, and the comment in the code says so now |
| Status rows | yes | partly | **Corrected on 1 January.** Both said "unsupported, by platform" on the strength of one refusal sentence, which said a linked device is never given other people's statuses. The bridge's own settings say otherwise - it downloads status media by default and skips statuses when auto-marking read - and `ChatKind::Status` exists for that chat, so the posts arrive and are stored. What is missing is a projection, not the data; and status privacy is a privacy setting rather than a status list. The row is marked inferred rather than code because the evidence is the bridge's settings, not a captured status message - the first person with a phone should check it and change the label |
| Receive an incoming call event | yes | built | **Corrected on 1 January.** This row said "missing - the bridge has no call event in the routes the client knows". The routes have no call entry, which is true, but a call arrives as a webhook event rather than through a route: the bridge documents all four, the bridge client maps all four, and the daemon handles all four. What is missing is only the ability to answer one, which `call_start` and its siblings refuse on purpose |
| Poll results as they arrive | yes | built | **Corrected on 1 January.** This row said "partly - votes come in as messages; there is no computed tally in the protocol that I found". The tally is there: `store.rs:1366-1394` recounts every option and `my_votes` on every vote, `set_poll_options` recounts when a definition arrives late, and `PollChanged` carries the whole poll. The row above is the corrected one; this line is here so a reader knows the table was re-read rather than quietly edited |
| The daemon's own log | n/a | **built** | `<config home>/joney.log` at `info` (the terminal keeps `warn`), rotated at a megabyte to `joney.log.1`, `joney doctor` prints the path and the last twenty lines; the sidecar's stderr is forwarded into the same file. Written and tested, not run | code |
