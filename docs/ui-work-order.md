# The UI work order: every command no screen sends yet

The daemon answers 124 commands. The interface in `crates/joney-tui` constructs 31 of them. The
other 93 are written, tested against the fake bridge, and reachable by nothing a person can press.
This is the list of those, in the order a person meets them, with what each screen has to show and
what it still needs from the daemon.

How the list was made, so it can be checked: the variant list comes from the `Command` enum; the
screens come from `docs/ui-spec.md`; "sent" means a `Command::X` constructed in
`crates/joney-tui/src` - a match arm that only reads a reply does not count. The counts are in the
commit that adds this file.

Read the "needs" column as work on this side unless it says the bridge. `refused` means the daemon
answers `unsupported` with a sentence and the bridge has no route: the screen can be built, but it
will show that sentence, so it is a screen that waits for a route rather than one that waits for
the interface.

## The order

### 1. Accounts (10.3)
| command | the screen shows | needs |
| --- | --- | --- |
| `account_logout` | the account row, with the phone's name and state, and a Log out that asks first | the confirm; `AccountState` already pushes the result |
| `account_reconnect` | the same row, when the state is `Reconnecting` or `LoggedOut` | nothing new - the event carries the state |

### 2. Chat list (10.4)
| command | the screen shows | needs |
| --- | --- | --- |
| `avatar` | the contact's photo in the row and on the header | the reply is the picture's bytes (or "there is no picture to see"), so the screen keeps its own cache, and there is no event when a photo changes: refetch on `ChatUpsert` or add one |
| `contact_info` | the card behind a name: number, about, business badge | answers `ContactInfo`, where everything but the jid is optional: the address-book path has a name and a number and says so by leaving about and the badge absent |

### 3. Conversation (10.5)
| command | the screen shows | needs |
| --- | --- | --- |
| `typing` | "typing..." in the header while the other side is | the `ChatPresence` event exists; the screen needs a timeout so it does not stick |
| `mark_played` | a voice note stops being new | nothing new |
| `disappearing` | the timer in the header and on each message | `Chat.ephemeral_secs` already carries it, 0 for off, so the header has its number without a new field. The reply is empty and no event carries the new value, so the screen sets it on its own row when the daemon answers ok |
| `chat_get` | one chat, refetched | nothing new |
| `chat_clear` | the chat empties, its row stays | a confirm, and it is local-only: say so on the button |
| `chat_delete` | the chat disappears | a confirm; `ChatRemoved` already pushes it |

### 4. Composing (10.6)
| command | the screen shows | needs |
| --- | --- | --- |
| `send_link` | a composer that previews a pasted URL with its caption | the reply is empty; the row arrives as `SendResult { client_id }` and then `MessageNew`, which is the same path `send_text` already takes, so the composer matches on the client id it chose |
| `send_contact` | a contact card in the thread | same empty reply and the same `SendResult` correlation |
| `send_location` | a pin, with its name and address | same empty reply and the same `SendResult` correlation |
| `send_poll` | the poll sheet: question, options, one or many | same empty reply and the same `SendResult` correlation; `PollChanged` pushes the votes after that |

### 5. Message actions (10.12)
| command | the screen shows | needs |
| --- | --- | --- |
| `message_info` | the info sheet: one message's status and its edit history | the reply is `MessageInfo { message, ack, starred, edited_at, edits }` - a single ack, not a per-person list. "Read by whom" needs a field and a bridge route that do not exist, so build the sheet on what is there or say what it cannot show |

### 6. Search (10.13)
| command | the screen shows | needs |
| --- | --- | --- |
| `search_all` | the global search, grouped by chat, with a count per chat | the reply is a flat `Vec<SearchHit>` (chat jid, chat name, message): grouping by chat is the screen's work, and the highlight rule is the screen's too |
| `load_around` | "jump to this date" in a long chat | nothing new |

### 7. Scheduled sends (10.29)
| command | the screen shows | needs |
| --- | --- | --- |
| `schedule_send` | the clock button in the composer, and the time it will go | the reply is the schedule's id and time, not a message: nothing appears in the transcript until it fires |
| `schedules_list` | the scheduled list, with each one's state | answers `Vec<Schedule>`, a protocol type |
| `schedule_change` | pause, resume and cancel on one row | answers the changed `Schedule`; a failed schedule already arrives as a line in its chat |

### 8. Groups (10.16)
| command | the screen shows | needs |
| --- | --- | --- |
| `group_participants` | the member list with roles | nothing new |
| `group_add`, `group_remove` | add from contacts, remove with a confirm | nothing new |
| `group_promote`, `group_demote` | the role menu on a member | nothing new |
| `group_set` | the group's name, topic, locked, announce, member-add mode, join approval, disappearing | the field enum is `GroupField`; the screen needs a row per field and a save per row |
| `group_invite`, `group_revoke_invite` | the invite link sheet | nothing new |
| `group_join` | "join this group" from a link | nothing new |
| `group_leave` | leave, with a confirm | nothing new |
| `group_requests` | the pending join requests | nothing new |
| `group_request` | approve or deny one | nothing new |
| `group_info_from_link` | the card a link shows before joining: name, photo, member count | nothing new |
| `group_create` | the new-group sheet, then the member picker | nothing new |
| `group_export`, `group_export_participants` | export members as a CSV, and where it landed | nothing new; both answer a path |

### 9. Channels (10.18)
| command | the screen shows | needs |
| --- | --- | --- |
| `channel_info` | the channel header: name, description, subscriber count, verified | nothing new |
| `channel_messages` | the posts, newest first, with a "load older" | nothing new |
| `channel_follow`, `channel_mute` | the follow and mute toggles | nothing new |
| `channel_directory` | find a channel by name | the bridge needs a country to browse; the screen offers search only, and says why |
| `channel_create` | the new-channel sheet | nothing new |
| `channel_live_updates`, `channel_subscribe_live_updates`, `channel_unsubscribe_live_updates`, `channel_message_updates` | a live channel: new posts appear without a refresh | `NewsletterUpdate` exists; the toggle state is the bridge's, not ours, so the screen reads it back. `channel_live_updates` answers `Vec<ChannelSubscription>` |
| `channel_download` | the file behind a post | nothing new; the reply says where it landed |
| `channel_update` | editing a channel's name and description | refused: the bridge has no route, and the sentence says the phone is where it is edited |

### 10. Labels (10.25)
| command | the screen shows | needs |
| --- | --- | --- |
| `label_create`, `label_rename`, `label_delete` | the label manager: a colour per label, rename in place, delete with a confirm | nothing new; `LabelChanged` pushes the set |
| `label_add`, `label_remove` | a label menu on a chat | nothing new |

### 11. Status (10.8)
| command | the screen shows | needs |
| --- | --- | --- |
| `send_status` | post a status: text, photo, video, with a caption | nothing new |
| `delete_status` | delete one of mine | nothing new |
| `status_list` | other people's statuses | refused, and cannot be built on a linked device: the sentence says so |
| `status_privacy` | who sees my status | refused, same reason |

### 12. Lists that are not chats (10.31)
| command | the screen shows | needs |
| --- | --- | --- |
| `groups_list` | the groups tab | answers `Vec<GroupSummary>`, a protocol type |
| `newsletters_list` | the channels tab | answers the same `ChannelList` the directory does |
| `labels_list` | the label rail | nothing new |
| `blocklist_list` | the blocked list in settings | nothing new |
| `starred_list` | starred messages, newest first | the reply is the same `Vec<SearchHit>`; the index behind it is new and is the one query that has never run on a real history |

### 13. Privacy, block and profile (10.22)
| command | the screen shows | needs |
| --- | --- | --- |
| `privacy_get` | the privacy settings screen: last seen, photo, about, read receipts | nothing new |
| `privacy_set` | changing one of them | refused: the bridge has no route |
| `block` | block or unblock from a chat | nothing new |
| `profile_get` | my name, about and photo in settings | nothing new |
| `profile_set` | editing them | nothing new |
| `profile_photo_remove` | removing my photo | nothing new |
| `business_profile` | the business badge and hours on a contact | nothing new |
| `contact_check` | "is this number on WhatsApp" in a new-chat field | nothing new |

### 14. Devices (10.30)
| command | the screen shows | needs |
| --- | --- | --- |
| `device_get` | one linked device: name, platform, when it was last seen | nothing new |
| `device_remove` | remove a device, with a confirm that says the phone stays | nothing new |
| `device_passkey`, `device_passkey_response`, `device_passkey_confirm` | the passkey step when the bridge asks for one | a screen for a step that arrives mid-login; the request and the answer are strings the bridge defines |
| `device_webhook`, `device_webhook_patch` | the webhook the bridge delivers to | nothing new |
| `device_proxy`, `device_proxy_set`, `device_proxy_check` | the proxy the bridge uses, and a test button | `device_proxy_check` takes an optional URL, so the test can be run against a candidate before saving |

None of the device commands has an event: the list is what the daemon answered when it was asked.
A screen that stays open needs a refresh, not a subscription, until there is a `DeviceChanged`.

### 15. Calls (10.21)
| command | the screen shows | needs |
| --- | --- | --- |
| `call_start`, `call_answer`, `call_reject`, `call_hangup`, `call_state` | nothing: there is no call UI | refused: the bridge has no call routes. `CallOffer` and `CallState` events exist and nothing sends them, so a call arriving now is invisible |

### 16. Community (10.20)
| command | the screen shows | needs |
| --- | --- | --- |
| `community_info`, `community_link`, `community_unlink` | a community's groups and its announcement channel | refused: the bridge has no routes |

### 17. Diagnostics (10.27)
| command | the screen shows | needs |
| --- | --- | --- |
| `diagnostics` | the diagnostics screen: the bridge's own metrics and the app's | each half can be missing; the reply names which, and the screen has to draw that rather than fail |
| `storage_info` | how much the store and the media cache take | `media_cache_bytes` is the cap, not the current size: label it as the cap |

## Replies that are still not a protocol type

The ones that were bridge models are mapped now: `Schedule`, `ChannelSubscription`, `GroupSummary`,
`ChannelList` for the channel tab, and `ContactInfo` with its optional fields. What is left:

- **`serde_json::Value` straight from the bridge:** the eleven `device_*` commands,
  `business_profile` and `contact_check`. Each answers whatever the bridge's own model holds, and
  the interface reads it untyped. Typing them means reading those bridge models first and deciding
  which fields a screen is allowed to depend on - one commit per model, and none of them invented.
- **A small object built in the arm:** `group_invite` and `group_revoke_invite` (`link`),
  `send_status` (`post_id`), `chat_clear` (`cleared`), `channel_download` (`path`, `size`, `post`),
  `schedule_send` (the schedule's id and time). A `{"link": ...}` is fine to read; it is the
  decision to leave it that way that has not been made.

## What this order is not

It is not a count of work. Several of these are one menu on a screen that already exists (labels,
block, star), and several are a whole screen with its own state (channels, devices, status). The
order is the order a person meets them, which is the order that makes the app feel whole soonest:
a chat you can label, star, search and schedule is a chat; a settings screen with a passkey flow in
it is a settings screen.
