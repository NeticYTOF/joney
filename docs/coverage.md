# Coverage against WhatsApp Web

1 January 2027, against `e08983d`. This is a reading of the code, not a run: nothing
here has been exercised against a real phone.

How to read the proof column: every row was settled against the code today, with the
command, the line or the route that proves it. The "WhatsApp Web" column is my
recollection of what WhatsApp offers, and nobody has checked it against WhatsApp's
own documentation, so a row is a statement about joney first and about WhatsApp
second.

## How the bridge surface was read

`joney-bridge/src/client.rs` contains every route joney calls on the bridge: 76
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

Line numbers point at `crates/joney-daemon/src/commands.rs` and were re-checked on
1 January; they drift whenever that file grows, so the command name in the same cell is the
durable part. A row marked **built** is a command that answers with real data; **partly** and
**missing** name what is not there.

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Chat list, from the local store | yes | built | `Command::ChatsList`, `commands.rs:44`; `store::chats` | code |
| One chat's row | yes | built | `ChatGet`, `commands.rs:60` | code |
| A window of messages, newest first | yes | built | `LoadMessages`, `commands.rs:66` | code |
| Older history from the phone | yes | built | `LoadOlder` `:120`; `history::ask_phone` | code |
| Jump to a date | yes | built | `LoadAround`, `commands.rs:125` | code |
| Send text | yes | built | `SendText`, `commands.rs:147` | code |
| Reply, and mentions | yes | built | `reply_to` and `mentions` on `SendText`, `:147` | code |
| Edit a sent message | yes | built | `Edit`, `commands.rs:373` | code |
| Delete for everyone | yes | built | `Revoke`, `commands.rs:402` | code |
| Delete for me | yes | built | `DeleteLocal`, `commands.rs:425` | code |
| Forward | yes | built | `Forward`, `commands.rs:482` | code |
| Star | yes | built | `Star`, `commands.rs:458`; `StarredList` `:1353` | code |
| Search inside a chat | yes | **built, but a full scan** | `SearchInChat`, `commands.rs:1384`; `store::search` reads every message in the chat under the store lock (see `docs/open-findings.md`) | code |
| Search across chats | yes | **built, but a full scan** | `SearchAll`, `commands.rs:1226`; the same `store::search` with no chat filter | code |
| Pin a chat | yes | built | `Pin`, `commands.rs:613` | code |
| Mute a chat | yes | built | `Mute`, `commands.rs:633`, nearest of 8h/week/always | code |
| Archive a chat | yes | built | `Archive`, `commands.rs:661` | code |
| Disappearing messages per chat | yes | built | `Disappearing`, `commands.rs:689` | code |
| Drafts | yes | built | `DraftSet`, `commands.rs:1310` | code |
| Clear a chat's history | yes | built | `ChatClear`, `commands.rs:1295` | code |
| Delete a chat | yes | built | `ChatDelete`, `commands.rs:1279` | code |
| Mark read, mark unread | yes | built | `MarkRead` `:513`, `MarkUnread` `:566` | code |
| Unread counts and previews | yes | built | `history::landed`, `link.rs` preview and unread writes | code |
| Pin a message inside a chat | yes | **missing, no bridge route** | the route list has `/chat/{}/pin` (pinning a chat) and nothing that pins a message | code |
| Keep a message when it would disappear ("keep in chat") | yes | **missing, no bridge route** | no route touches a disappearing message's retention; `/chat/{}/disappearing` only sets the timer | code |
| Broadcast lists | yes | **missing, no bridge route** | no broadcast route anywhere in the list | code |
| Location, live location, contact card | yes | **missing, no bridge route** | `/send/{field}` takes the media kinds only (`image`, `video`, `audio`, `file`, `sticker`), and `models.rs:162` says the REST view carries no location | code |
| Message info: delivery and read receipts | yes | **partly** | `MessageInfo` (`commands.rs:1342-1367`) answers from the store - the row's ack, its star, its edits - and never asks the bridge, because there is nothing to ask: the bridge's routes have no per-message info endpoint, only actions on a message (`revoke`, `react`, `pin`, `star` and the rest). A per-recipient list is not available from anything joney can call | code |
| Chat wallpaper, theme, density | yes | not here | interface work; no daemon question | code |

## Media

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Send image, video, gif, audio, voice, sticker, document | yes | built | `SendMedia`, `commands.rs:202`; kinds mapped in `joney-bridge/src/host.rs:140-157` | code |
| Voice note (push to talk) | yes | built | `voice_note` on `SendMedia`, `:202` | code |
| Caption and reply on a file | yes | built | `caption`, `reply_to` on `SendMedia` | code |
| Send view-once | yes | built | `view_once` on `SendMedia` | code |
| Download media on demand | yes | built | `DownloadMedia`, `commands.rs:729`; streamed to disk through `fetch_to_file` | code |
| Receive view-once media | yes | built | `models.rs:422` carries `view_once`, and `link.rs:917` maps it onto the media it stores | code |
| Sticker packs, browse and add | yes | **missing, no bridge route** | a sticker can be sent (`/send/{field}` with `sticker`); no route browses or adds a pack | code |
| Media tiles in the thread | yes | not here | interface work; the daemon decodes nothing for the screen | code |

## Groups and communities

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Group info | yes | built | `GroupInfo`, `commands.rs:842` | code |
| Participant list | yes | built | `GroupParticipants`, `commands.rs:859` | code |
| Create a group | yes | built | `GroupCreate`, `commands.rs:864` | code |
| Add, remove, promote, demote | yes | built | `GroupAdd` `:916`, `GroupRemove` `:919`, `GroupPromote` `:922`, `GroupDemote` `:925` | code |
| Invite link, revoke it, join by link | yes | built | `GroupInvite` `:903`, `GroupRevokeInvite` `:955`, `GroupJoin` `:963` | code |
| Leave a group | yes | built | `GroupLeave`, `commands.rs:911` | code |
| Join requests, approve and reject | yes | built | `GroupRequests` `:968`, `GroupRequest` `:976` | code |
| Group name, topic, locked, announce, member-add mode, join approval | yes | built | `GroupSet`, `commands.rs:929-945` | code |
| Group photo | yes | built | `GroupPhoto`, `commands.rs:901` | code |
| Export the participant list | no (it is joney's) | built | `GroupExportParticipants`, `commands.rs:885` | code |
| History for a newly added member | yes | **missing, no bridge route** | `/group/participants` takes participants and `send_invite`; there is no history flag | code |
| Communities: read one | yes | **unsupported** | `commands.rs:1201-1207`, the bridge cannot list a community | code |
| Communities: create or administer | yes | **unsupported** | same arm; also not given to a linked device (spec 3.2) | code |

## Status, channels, labels

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Post a text status, with background and font | yes | built | `SendStatus`, `commands.rs:1093-1098` | code |
| Post an image or video status with a caption | yes | built | `SendStatus`, `commands.rs:1093-1106` | code |
| Delete a status | yes | built | `DeleteStatus`, `commands.rs:1133` | code |
| See other people's statuses | yes | **missing, and buildable** | **Inferred, not captured:** the posts arrive as messages on the `status@broadcast` chat, because the bridge has a setting to ignore their media (`WHATSAPP_IGNORE_STATUS_MEDIA`) and another that skips them when auto-marking read - both of which exist because they arrive - and `ChatKind::Status` already exists for that chat, so what arrives is stored. Nothing projects them as statuses: `status_list` refuses, and now says that instead of saying the platform hides them. The proof is one captured status message in the store; until then this row is an inference from the bridge's own settings | inferred |
| Status privacy | yes | **partly** | not a status list at all: who may see yours is one of the privacy settings, and `PrivacyGet` (`commands.rs:1178`) answers them read-only. `status_privacy` refuses with its own sentence now, and could be answered from `privacy_get` once that payload is mapped | code |
| Channel info, create, follow, mute, messages, directory | yes | built | `commands.rs:1038-1090` | code |
| Change a channel's name or description | yes | **unsupported, by bridge** | `commands.rs:1048-1052` | code |
| Labels: list, create, rename, delete, add to chat, remove | yes (Business) | built | `commands.rs:695-723` | code |

## Polls, reactions, presence

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Create a poll | yes | built | `SendPoll`, `commands.rs:981` | code |
| Vote, and withdraw a vote | yes | built | `PollVote`, `commands.rs:1018` | code |
| Poll results as they arrive | yes | built | a vote from the wire goes through `link.rs:747-775`, `store.rs:1366` recounts every option and fills `my_votes`, and `PollChanged` carries the whole poll; a vote that arrives before the options are known takes them from its own payload (`link.rs:755-762`), and one taken back is recounted as an empty pick | code |
| React and unreact | yes | built | `React` `:320`, `Unreact` `:348` | code |
| Typing indicator | yes | built | `Typing`, `commands.rs:599` | code |
| Voice note played | yes | built | `MarkPlayed`, `commands.rs:590` | code |
| Presence subscription | yes | built | `PresenceSubscribe`, `commands.rs:1030` | code |
| Being seen online (a setting) | yes | built | `[client] presence`, sent by `link::settle` | code |

## Account, profile, privacy, blocking

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Pair with a QR | yes | built | `AccountLoginQr`, `commands.rs:1456`; drawn in the terminal | code |
| Pair with a code | yes | built | `AccountLoginCode`, `commands.rs:1473` | code |
| List device slots | yes | built | `AccountList`, `commands.rs:1445` | code |
| Log out a device, reconnect | yes | built | `AccountLogout` `:1473`, `AccountReconnect` `:1494` | code |
| Read the profile | yes | built | `ProfileGet`, `commands.rs:1160` | code |
| Change name, about, push name | yes | built | `ProfileSet`, `commands.rs:1515` | code |
| Read privacy settings | yes | **partly** | `PrivacyGet` (`commands.rs:1178-1193`) answers five settings from `GET /user/my/privacy` with `writable: false`, and `privacy_set` refuses because the bridge can only read them. `about` comes back empty because the client's model has no field for it (`models.rs:256-264`) - **not** because the bridge is known to leave it out; that claim was in a comment and nothing supports it, so a field the bridge may well send is dropped silently | inferred |
| Change privacy settings | yes | **unsupported, by bridge** | `commands.rs:1181-1185`; the sidecar can, the bridge cannot | code |
| Blocklist, block and unblock | yes | built | `BlocklistList` `:1186`, `Block` `:1307` | code |
| Business profile | yes | built | `BusinessProfile`, `commands.rs:1155` | code |
| Catalog, products, orders | yes (Business) | **missing, no bridge route** | no catalog or product route in the list | code |
| Contacts: list, info, check a number | yes | built | `ContactList` `:749`, `ContactInfo` `:781`, `ContactCheck` `:1318` | code |
| Profile photos | yes | built | `Avatar`, `commands.rs:820`, cached | code |
| Linked devices other than joney | yes | **bridge limitation** | `/devices` is the bridge's own slots (`client.rs:277`), not the phone's linked devices; there is no route for those | code |

## Calls

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Start, answer, reject, hang up | yes | **unsupported, declared** | `commands.rs:1419-1426`, `CALLS_NOT_BUILT` | code |
| Call state for a call screen | yes | **unsupported, declared** | `commands.rs:1208` | code |
| Receive an incoming call event | yes | built, when the bridge sends them | the webhook carries `call.offer`, `call.accept`, `call.reject` and `call.terminate` (the bridge's own `docs/webhook-payload.md:34-37`), `joney-bridge/src/events.rs:264-267` maps all four, and `link.rs:633-644` turns them into `CallOffer` and `CallState`. They arrive only if the bridge was started with those events in `WHATSAPP_WEBHOOK_EVENTS`, which is the operator's setting rather than joney's | code |

## The daemon's own surface (not WhatsApp's)

| Feature | joney | Proof |
| --- | --- | --- |
| Protocol handshake | built | `Hello`, `commands.rs:34` |
| Event subscription | built | `Subscribe`, `commands.rs:32` |
| Daemon health and diagnostics | built | `DaemonStatus`, `commands.rs:1544` |
| Storage figures and cache clearing | built | `StorageInfo` `:1392`, `ClearCache` `:1234` |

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
