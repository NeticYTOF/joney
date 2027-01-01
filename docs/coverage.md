# Coverage against WhatsApp Web

1 January 2027, against `e08983d`. This is a reading of the code, not a run: nothing
here has been exercised against a real phone.

How to read the confidence column:

- **code** - read today in this repository, with the line that proves it.
- **memory** - my recollection of what WhatsApp Web offers. Nobody has checked it
  against WhatsApp's own documentation, and a row marked this way is a question to
  answer, not a fact.

The UI half is not in this table. The interface is being built separately, so a
"built" row means the daemon answers the command with real data from the bridge or
the store, not that a screen draws it.

## Chats and messages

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
| Search inside a chat | yes | built | `SearchInChat`, `commands.rs:1368`, over the store's index | code |
| Search across chats | yes | built | `SearchAll`, `commands.rs:1210` | code |
| Pin a chat | yes | built | `Pin`, `commands.rs:613` | code |
| Mute a chat | yes | built | `Mute`, `commands.rs:633`, nearest of 8h/week/always | code |
| Archive a chat | yes | built | `Archive`, `commands.rs:661` | code |
| Disappearing messages per chat | yes | built | `Disappearing`, `commands.rs:689` | code |
| Drafts | yes | built | `DraftSet`, `commands.rs:1294` | code |
| Clear a chat's history | yes | built | `ChatClear`, `commands.rs:1279` | code |
| Delete a chat | yes | built | `ChatDelete`, `commands.rs:1263` | code |
| Mark read, mark unread | yes | built | `MarkRead` `:513`, `MarkUnread` `:566` | code |
| Unread counts and previews | yes | built | `history::landed`, `link.rs` preview and unread writes | code |
| Pin a message inside a chat | yes | **missing** | no `Command` variant for it | code / memory |
| Keep a message when it would disappear ("keep in chat") | yes | **missing** | no `Command` variant | memory |
| Broadcast lists | yes | **missing** | no `Command` variant | memory |
| Location, live location, contact card | yes | **missing** | `MediaKind` has image, video, gif, audio, voice, sticker, document and nothing else (`joney-protocol`) | code / memory |
| Message info: delivery and read receipts | yes | **partly** | `MessageInfo`, `commands.rs:1326`, answers the local row's ack, edits and star, with no per-recipient list | code |
| Chat wallpaper, theme, density | yes | not here | interface work, not the daemon's | memory |

## Media

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Send image, video, gif, audio, voice, sticker, document | yes | built | `SendMedia`, `commands.rs:202`; kinds mapped in `joney-bridge/src/host.rs:140-157` | code |
| Voice note (push to talk) | yes | built | `voice_note` on `SendMedia`, `:202` | code |
| Caption and reply on a file | yes | built | `caption`, `reply_to` on `SendMedia` | code |
| Send view-once | yes | built | `view_once` on `SendMedia` | code |
| Download media on demand | yes | built | `DownloadMedia`, `commands.rs:729`; streamed to disk through `fetch_to_file` | code |
| Receive view-once media | yes | unsure | the wire has the flag; I did not trace what the daemon does with it | memory |
| Sticker packs, browse and add | yes | **missing** | no `Command` variant | memory |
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
| History for a newly added member | yes | **missing** | no `Command` variant, and the bridge's add takes no such flag | memory |
| Communities: read one | yes | **unsupported** | `commands.rs:1201-1207`, the bridge cannot list a community | code |
| Communities: create or administer | yes | **unsupported** | same arm; also not given to a linked device (spec 3.2) | code |

## Status, channels, labels

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Post a text status, with background and font | yes | built | `SendStatus`, `commands.rs:1093-1098` | code |
| Post an image or video status with a caption | yes | built | `SendStatus`, `commands.rs:1099-1112` | code |
| Delete a status | yes | built | `DeleteStatus`, `commands.rs:1133` | code |
| See other people's statuses | yes | **unsupported, by platform** | `commands.rs:1136-1140`: a linked device is not given them | code |
| Status privacy | yes | **unsupported, by platform** | same arm | code |
| Channel info, create, follow, mute, messages, directory | yes | built | `commands.rs:1038-1090` | code |
| Change a channel's name or description | yes | **unsupported, by bridge** | `commands.rs:1048-1052` | code |
| Labels: list, create, rename, delete, add to chat, remove | yes (Business) | built | `commands.rs:695-723` | code |

## Polls, reactions, presence

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Create a poll | yes | built | `SendPoll`, `commands.rs:981` | code |
| Vote, and withdraw a vote | yes | built | `PollVote`, `commands.rs:1018` | code |
| Poll results as they arrive | yes | **partly** | votes come in as messages; there is no computed tally in the protocol that I found | code |
| React and unreact | yes | built | `React` `:320`, `Unreact` `:348` | code |
| Typing indicator | yes | built | `Typing`, `commands.rs:599` | code |
| Voice note played | yes | built | `MarkPlayed`, `commands.rs:590` | code |
| Presence subscription | yes | built | `PresenceSubscribe`, `commands.rs:1030` | code |
| Being seen online (a setting) | yes | built | `[client] presence`, sent by `link::settle` | code |

## Account, profile, privacy, blocking

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Pair with a QR | yes | built | `AccountLoginQr`, `commands.rs:1440`; drawn in the terminal | code |
| Pair with a code | yes | built | `AccountLoginCode`, `commands.rs:1457` | code |
| List device slots | yes | built | `AccountList`, `commands.rs:1429` | code |
| Log out a device, reconnect | yes | built | `AccountLogout` `:1473`, `AccountReconnect` `:1494` | code |
| Read the profile | yes | built | `ProfileGet`, `commands.rs:1147` | code |
| Change name, about, push name | yes | built | `ProfileSet`, `commands.rs:1499` | code |
| Read privacy settings | yes | **partly** | `PrivacyGet`, `commands.rs:1165`, answers with `writable: false` and no `about` | code |
| Change privacy settings | yes | **unsupported, by bridge** | `commands.rs:1181-1185`; the sidecar can, the bridge cannot | code |
| Blocklist, block and unblock | yes | built | `BlocklistList` `:1186`, `Block` `:1307` | code |
| Business profile | yes | built | `BusinessProfile`, `commands.rs:1142` | code |
| Catalog, products, orders | yes (Business) | **missing** | no `Command` variant | memory |
| Contacts: list, info, check a number | yes | built | `ContactList` `:749`, `ContactInfo` `:781`, `ContactCheck` `:1318` | code |
| Profile photos | yes | built | `Avatar`, `commands.rs:820`, cached | code |
| Linked devices other than joney | yes | **missing** | joney lists slots and can log one out; there is no command to see or manage other linked devices | memory |

## Calls

| Feature | WhatsApp Web | joney | Proof | Confidence |
| --- | --- | --- | --- | --- |
| Start, answer, reject, hang up | yes | **unsupported, declared** | `commands.rs:1419-1426`, `CALLS_NOT_BUILT` | code |
| Call state for a call screen | yes | **unsupported, declared** | `commands.rs:1208` | code |
| Receive an incoming call event | yes | **missing** | the bridge has no call event in the routes the client knows | code |

## The daemon's own surface (not WhatsApp's)

| Feature | joney | Proof |
| --- | --- | --- |
| Protocol handshake | built | `Hello`, `commands.rs:34` |
| Event subscription | built | `Subscribe`, `commands.rs:32` |
| Daemon health and diagnostics | built | `DaemonStatus`, `commands.rs:1528` |
| Storage figures and cache clearing | built | `StorageInfo` `:1392`, `ClearCache` `:1234` |

## What this table says about what is next

Three kinds of row are mixed together here, and they need different answers:

1. **Missing because nobody has written it**: message pinning, keep-in-chat, broadcast
   lists, location and contact-card sends, sticker packs, catalogs, managing other
   linked devices, group history for new members. These are buildable, and the
   bridge's route list decides which are cheap.
2. **Unsupported because the platform will not**: other people's statuses, communities,
   and the call surface. These should stay declared with a sentence rather than be
   attempted, and the sentence already exists in the code.
3. **Partly, because one half is missing**: privacy (read but not write), message info
   (no per-recipient receipts), polls (no tally), and the media types that are not in
   `MediaKind`.

The rows marked **memory** are the ones to check before building: a feature WhatsApp
Web has that the bridge has no route for is not a joney gap, and the route list in
`joney-bridge/src/client.rs` is where that is settled.
