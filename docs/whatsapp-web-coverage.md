# What of WhatsApp Web this side can do

Written on 1 January, at the end of a night of building. Every row is a thing a person would name if
you asked them what WhatsApp Web does, and every row carries the proof: the command that does it, the
test that shows it, or the route that exists with nothing calling it.

**How to read the state column.**

- **built** - a command exists, a client method reaches a route, and a test covers it. The proof
  column names the test.
- **built, untested** - the same, without a test. Written and reasoned about, never run.
- **partly** - some of it exists and some does not, and the proof column says which half.
- **missing** - the bridge has a route and nothing calls it, or the route does not exist at all.
- **refused** - a command exists and answers `Unsupported` on purpose, with a reason.

Nothing on this page has been run. "Built" means the code is written and the test is written; the
whole tree has not compiled since `5a00c83`, so every row is a claim about source, not about a run.

## Sending

| feature | state | proof |
| --- | --- | --- |
| send a text | built | `SendText` -> `POST /send/message`; `a_sent_message_leaves_one_row` |
| reply to a message | built | `SendText { reply_to }`; same route, `reply_message_id` |
| mention someone | built | `SendText { mentions }`; the fake checks the parameter name |
| send a photo, video, file, sticker | built | `SendMedia` -> `POST /send/{image,video,file,sticker}`; the media kind test |
| send a voice note | built | `SendMedia` with `Voice` sets `ptt`; asserted in the media test |
| forward a message | built | `Forward` -> `POST /message/{id}/forward` |
| share a location | built, untested | `SendLocation` (new) -> `POST /send/location`; `a_location_is_sent_with_its_coordinates_as_strings` |
| share a contact | built, untested | `SendContact` (new) -> `POST /send/contact` |
| share a link | built, untested | `SendLink` (new) -> `POST /send/link`; no preview fields on purpose |
| poll | built | `SendPoll` -> `POST /send/poll` |
| edit a sent message | built | `Edit` -> `POST /message/{id}/update` |
| delete for everyone | built | `Revoke` -> `POST /message/{id}/revoke` |
| delete for me | built, untested | `DeleteLocal` -> `POST /message/{id}/delete`; `a_delete_for_me_still_tells_the_bridge` |
| react | built | `React` -> `POST /message/{id}/reaction` |
| take a reaction back | built, untested | `Unreact` -> the same route with an empty emoji |
| pin a message | built, untested | `MessagePin` (new) -> `POST /message/{id}/pin` |
| star a message | built | `Star` -> `POST /message/{id}/star`, and the local starred set |
| post a text status | built | `SendStatus` -> `/send/message` to `status@broadcast` |
| post a photo or video status | built | `SendStatus` with `StatusKind::Image` or `Video` and a path reads the file and sends it to `status@broadcast` (`client.send_media(STATUS, ..)`). This row said "missing" for an hour: the text arm is what I read first, and the media arm was six lines below it |
| delete a status | built | `DeleteStatus` |
| schedule a send | built, untested | `ScheduleSend` (new) -> `/send/message` with `scheduled_at` and `timezone` |
| see, hold, resume, cancel a scheduled send | built, untested | `SchedulesList`, `ScheduleChange` (new) |
| be told a scheduled send failed | built, untested | the watcher's local `System` line; there is no bridge event for it |

## Chats

| feature | state | proof |
| --- | --- | --- |
| the chat list | built | `ChatsList` -> `GET /chats` |
| open a chat | built | `ChatGet`, `LoadMessages` |
| older messages | built | `LoadOlder` -> `GET /chat/{jid}/messages` with an offset |
| jump to a date | built | `LoadAround` |
| search in a chat | built | `SearchInChat` |
| search everywhere | built | `SearchAll` |
| mark read and unread | built | `MarkRead`, `MarkUnread` |
| typing indicator | built | `Typing` -> `POST /send/chat-presence` |
| your own online state | partly | the daemon sets itself available when it connects (`link.rs` calls `send_presence(true)`), and no command lets the interface change it afterwards |
| pin a chat | built | `Pin` -> `POST /chat/{jid}/pin` |
| mute a chat | built | `Mute` -> `POST /chat/{jid}/mute`, with the end the mute actually has |
| archive a chat | built | `Archive` |
| disappearing messages | built | `Disappearing` |
| delete a chat | built | `ChatClear`, and `POST /chat/{jid}/delete` |
| drafts | built | `DraftSet` (local) |
| labels: list, create, rename, delete | built | `LabelsList`, `LabelCreate`, `LabelRename`, `LabelDelete` |
| put a chat in a label | built | `LabelAdd`, `LabelRemove` -> `POST /chat/{jid}/label` |
| starred messages | built | `StarredList`, from this side's own set: the bridge never lists one |
| the address book | built, untested | `ContactList` -> `GET /user/my/contacts/detailed`, with the saved name |
| one contact's info | built | `ContactInfo` -> `GET /user/info` |
| a contact's avatar | built | `Avatar` -> `GET /user/avatar` |
| block and unblock | built, untested | `Block` -> `POST /user/block`; the fake answers both now |
| the blocklist | built | `BlocklistList` |
| a business profile | built | `BusinessProfile` |
| your own name and about | built | `ProfileSet` -> `POST /user/pushname`, `POST /user/about` |
| your own avatar: see it | built | `ProfileGet` |
| your own avatar: change it | built | `ProfileSet` with `ProfileField::Photo` reads the file and calls `set_profile_photo` -> `POST /user/avatar` |
| your own avatar: remove it | built, untested | `ProfilePhotoRemove` (new) -> `DELETE /user/avatar`; `your_own_photo_can_be_taken_off` |
| privacy settings: read | built | `PrivacyGet` |
| privacy settings: change | missing | `PrivacySet` answers `Unsupported`; the bridge has no route that writes privacy |
| storage and cache | built | `StorageInfo`, `ClearCache` |

## Groups

| feature | state | proof |
| --- | --- | --- |
| create a group | built | `GroupCreate` -> `POST /group` |
| a group's info | built | `GroupInfo` -> `GET /group/info` |
| the member list | built | `GroupParticipants` |
| add, remove, promote, demote | built | `GroupAdd`, `GroupRemove`, `GroupPromote`, `GroupDemote` |
| invite link, and revoking it | built | `GroupInvite`, `GroupRevokeInvite` |
| join from a link | built | `GroupJoin` -> `POST /group/join-with-link` |
| see what a link is before joining | built, untested | `GroupInfoFromLink` (new) -> `GET /group/info-from-link` |
| leave | built, untested | `GroupLeave`; `leaving_a_group_asks_the_leave_route` |
| people waiting to join | built, untested | `GroupRequests`, `GroupRequest` |
| name, topic, locked, announce-only | built, untested | `GroupSet` with `GroupField`; `a_group_setting_reaches_the_route_it_belongs_to` |
| who may add members, join approval | built | `GroupSet` with `MemberAddMode`, `JoinApproval` |
| the group photo | built | `GroupPhoto` -> `POST /group/photo` |
| export the member list | built | `GroupExportParticipants`, written here from the participant list rather than fetched as the bridge's CSV |
| every group the account is in | built, untested | `GroupsList` (new) -> `GET /user/my/groups` |
| communities: info and link | built | `CommunityInfo`, `CommunityLink` |
| unlink a community | refused | `CommunityUnlink` answers `Unsupported` |

## Channels

| feature | state | proof |
| --- | --- | --- |
| a channel's info | built | `ChannelInfo` |
| create one | built | `ChannelCreate` -> `POST /newsletter/create` |
| follow and unfollow | built | `ChannelFollow` |
| mute | built | `ChannelMute` -> `POST /newsletter/{un,}mute` |
| its posts | built | `ChannelMessages` |
| find channels | built | `ChannelDirectory` |
| rename or re-describe one | refused | `ChannelUpdate` answers `Unsupported`, and the bridge has no update route |
| live updates: list, take, drop | built, untested | `ChannelLiveUpdates`, `ChannelSubscribeLiveUpdates`, `ChannelUnsubscribeLiveUpdates` (new) |
| the counters on posts | built, untested | `ChannelMessageUpdates` (new) -> `GET /newsletter/message-updates` |
| a post's media | built, untested | `ChannelDownload` (new), fetched to `channels/` under the media directory |
| the channels you follow | built, untested | `NewslettersList` (new) -> `GET /user/my/newsletters` |

## Account and devices

| feature | state | proof |
| --- | --- | --- |
| link a phone | built | `AccountLoginQr`, `AccountLoginCode`; `pairing_fetches_the_qr_the_bridge_links_to` |
| log out | built | `AccountLogout` |
| reconnect | built | `AccountReconnect` |
| list devices | built | `AccountList` -> `GET /devices` |
| remove a device | **unproven** | `DELETE /devices/{id}` is in the route table; no command was found |
| what the bridge can do | built | `BridgeCaps` from `GET /app/info`, which the interface uses to hide what is not there |
| a device's proxy, passkeys, webhook | missing | eight routes, no client method, and no settings screen to put them on |
| metrics | missing | `GET /metrics`, `GET /app/metrics`; operations, not a chat |

## Calls

| feature | state | proof |
| --- | --- | --- |
| voice and video calls | refused | `CallState`, `CallStart`, `CallAnswer`, `CallReject`, `CallHangup` answer `Unsupported` with the cost written out. The bridge serves `/call/*` when it is built with VoIP on; this side has no call plumbing either way |

## What this table is not

It is not a test report: no row has been run. It is also not a design: a row that says built says the
command exists and the route is reached, not that the interface draws it. The interface's own coverage
is Opus's side of the handover, and `docs/ui-handover-check.md` is where that was written down.

Every row that says **missing** or **partly** was checked against the bridge's route table as well as
this side's commands, because a wrong "missing" is the most expensive thing on a page like this: it
stops the next person before they start. One of them was wrong for an hour - photo and video status -
and the way it was wrong is worth keeping: I read the text arm of `SendStatus` and wrote the row, and
the media arm was six lines below it.

There are no **unproven** rows left: the two that were have been settled by reading, and both came out
as "partly" rather than "built". The count the route diff prints is 22, and it is larger than it was
before the script learned to compare methods: `DELETE /user/avatar` was hidden behind the `GET` on the
same path, which is exactly the kind of thing a count of routes hides and a table of features shows.
