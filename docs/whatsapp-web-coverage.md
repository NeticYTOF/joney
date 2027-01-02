# What of WhatsApp Web this side can do

Written on 1 January, at the end of a night of building. Every row is a thing a person would name if
you asked them what WhatsApp Web does, and every row carries the proof: the command that does it, the
test that shows it, or the route that exists with nothing calling it.

**How to read the state column.**

- **built** - a command exists, a client method reaches a route, and a test covers it. The proof
  column names the test, by function name, and `scripts/test-gap.py` fails if that test is gone.
- **built, untested** - the same, without a test. Written and reasoned about, never run.
- **partly** - some of it exists and some does not, and the proof column says which half.
- **missing** - the bridge has a route and nothing calls it, or the route does not exist at all.
- **refused** - a command exists and answers `Unsupported` on purpose, with a reason.

Every row here has been run now: the gate compiled the whole tree on 2 January and ran 299 tests with
none failing (`scripts/gate.py`). What a row still does not mean is that it has met a real WhatsApp
session - `docs/coverage-tiers.md` says which rows have been driven against a real bridge and which
need his phone.

## Sending

| feature | state | proof |
| --- | --- | --- |
| send a text | built | `SendText` -> `POST /send/message`; `a_sent_message_leaves_one_row` - tests: `a_conflict_says_the_account_is_not_ready`, `a_message_that_comes_twice_is_shown_once`, `a_message_that_was_not_sent_is_kept_and_can_be_tried_again`, `a_mime_type_is_enough_and_a_missing_one_is_not_a_document` and 23 more |
| reply to a message | built | `SendText { reply_to }`; same route, `reply_message_id` - tests: `a_conflict_says_the_account_is_not_ready`, `a_message_that_was_not_sent_is_kept_and_can_be_tried_again`, `a_paced_send_says_why_and_not_how_long`, `a_question_does_not_wait_for_a_send` and 6 more |
| mention someone | built | `SendText { mentions }`; the fake checks the parameter name - tests: `a_conflict_says_the_account_is_not_ready`, `a_message_that_was_not_sent_is_kept_and_can_be_tried_again`, `a_paced_send_says_why_and_not_how_long`, `a_question_does_not_wait_for_a_send` and 6 more |
| send a photo, video, file, sticker | built | `SendMedia` -> `POST /send/{image,video,file,sticker}`; the media kind test - tests: `sending_and_what_becomes_of_it` |
| send a voice note | built | `SendMedia` with `Voice` sets `ptt`; asserted in the media test - tests: `sending_and_what_becomes_of_it` |
| forward a message | built | `Forward` -> `POST /message/{id}/forward` - tests: `sending_and_what_becomes_of_it` |
| share a location | built | `SendLocation` (new) -> `POST /send/location`; `a_location_is_sent_with_its_coordinates_as_strings` - tests: `a_location_is_sent_with_its_coordinates_as_strings` |
| share a contact | built | `SendContact` (new) -> `POST /send/contact` - tests: `a_contact_card_is_sent_with_the_bridges_field_names` |
| share a link | built | `SendLink` (new) -> `POST /send/link`; no preview fields on purpose - tests: `a_link_is_sent_without_a_guessed_preview` |
| poll | built | `SendPoll` -> `POST /send/poll` - tests: `sending_and_what_becomes_of_it` |
| edit a sent message | built | `Edit` -> `POST /message/{id}/update` - tests: `sending_and_what_becomes_of_it` |
| delete for everyone | built | `Revoke` -> `POST /message/{id}/revoke` - tests: `sending_and_what_becomes_of_it` |
| delete for me | built | `DeleteLocal` -> `POST /message/{id}/delete`; `a_delete_for_me_still_tells_the_bridge` - tests: `a_delete_for_me_still_tells_the_bridge`, `deleting_for_me_takes_the_row_out_of_the_store`, `starring_a_message_lists_it_and_unstarring_takes_it_back` |
| react | built | `React` -> `POST /message/{id}/reaction` - tests: `sending_and_what_becomes_of_it` |
| take a reaction back | built | `Unreact` -> the same route with an empty emoji - tests: `an_unreact_is_the_reaction_route_with_no_emoji` |
| pin a message | built | `MessagePin` (new) -> `POST /message/{id}/pin` - tests: `a_message_pin_is_not_a_chat_pin` |
| star a message | built | `Star` -> `POST /message/{id}/star`, and the local starred set - tests: `a_draft_is_set_read_back_and_taken_away_by_blank_text`, `starring_a_message_lists_it_and_unstarring_takes_it_back` |
| post a text status | built | `SendStatus` -> `/send/message` to `status@broadcast` - tests: `sending_and_what_becomes_of_it` |
| post a photo or video status | built | `SendStatus` with `StatusKind::Image` or `Video` and a path reads the file and sends it to `status@broadcast` (`client.send_media(STATUS, ..)`). This row said "missing" for an hour: the text arm is what I read first, and the media arm was six lines below it - tests: `sending_and_what_becomes_of_it` |
| delete a status | built | `DeleteStatus` - tests: `deleting_a_status_revokes_it_on_the_status_chat` |
| schedule a send | built | `ScheduleSend` (new) -> `/send/message` with `scheduled_at` and `timezone` - tests: `a_scheduled_send_is_a_schedule_and_not_a_message` |
| see, hold, resume, cancel a scheduled send | built | `SchedulesList`, `ScheduleChange` (new) - tests: `a_schedule_can_be_held_and_let_go`, `the_schedule_list_is_read_and_filtered` |
| be told a scheduled send failed | built | the watcher's local `System` line, whose text comes from `failed_schedule_text`; there is no bridge event for it - tests: `a_failed_schedule_line_says_so_and_carries_the_reason` |

## Chats

| feature | state | proof |
| --- | --- | --- |
| the chat list | built | `ChatsList` -> `GET /chats` - tests: `a_client_that_stops_reading_does_not_stall_its_own_lanes`, `a_question_does_not_wait_for_a_send` |
| open a chat | built | `ChatGet`, `LoadMessages` - tests: `a_live_payload_and_a_refetched_row_agree`, `a_message_that_comes_twice_is_shown_once`, `a_mime_type_is_enough_and_a_missing_one_is_not_a_document`, `a_page_for_another_chat_is_not_mixed_in` and 22 more |
| older messages | built | `LoadOlder` -> `GET /chat/{jid}/messages` with an offset - tests: `scrolling_up_goes_through_the_bridge_and_then_to_the_phone` |
| jump to a date | built | `LoadAround` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| search in a chat | built | `SearchInChat` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| search everywhere | built | `SearchAll` - tests: `a_pairing_code_is_asked_of_the_session_host_rather_than_the_bridge`, `a_search_across_chats_is_answered_rather_than_refused`, `deleting_for_me_takes_the_row_out_of_the_store` |
| mark read and unread | built | `MarkRead`, `MarkUnread` - tests: `marking_a_chat_unread_is_local`, `reading_a_chat_turns_their_ticks_blue` |
| typing indicator | built | `Typing` -> `POST /send/chat-presence` - tests: `typing_reaches_the_chat_presence_route` |
| your own online state | built | `PresenceSet { available }` -> `POST /send/presence`, `type` of `available` or `unavailable`. Turning it on stops the phone getting push notifications, so the switch goes both ways - tests: `the_online_state_is_a_switch` |
| pin a chat | built | `Pin` -> `POST /chat/{jid}/pin` - tests: `a_paced_command_is_the_rate_limited_code`, `a_timeout_is_the_timeout_code_and_not_a_send_warning`, `every_question_and_setting_is_one_the_bridge_knows` |
| mute a chat | built | `Mute` -> `POST /chat/{jid}/mute`, with the end the mute actually has - tests: `a_mute_is_stored_for_the_length_it_actually_has`, `every_question_and_setting_is_one_the_bridge_knows` |
| archive a chat | built | `Archive` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| disappearing messages | built | `Disappearing` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| delete a chat | built | `ChatClear`, and `POST /chat/{jid}/delete` - tests: `a_channel_directory_with_no_name_to_look_for_says_what_it_needs`, `clearing_a_chat_says_how_many_rows_went_and_leaves_nothing_showing`, `clearing_the_avatar_cache_takes_only_what_joney_wrote` |
| drafts | built | `DraftSet` (local) - tests: `a_draft_is_set_read_back_and_taken_away_by_blank_text`, `a_question_does_not_wait_for_a_send`, `a_session_state_reaches_the_account_row`, `the_same_state_twice_is_said_once` |
| labels: list, create, rename, delete | built | `LabelsList`, `LabelCreate`, `LabelRename`, `LabelDelete` - tests: `a_commands_name_matches_the_tag_it_travels_under`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on`, `every_question_and_setting_is_one_the_bridge_knows` and 1 more |
| put a chat in a label | built | `LabelAdd`, `LabelRemove` -> `POST /chat/{jid}/label` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| starred messages | built | `StarredList`, from this side's own set: the bridge never lists one - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| the address book | built | `ContactList` -> `GET /user/my/contacts/detailed`, with the saved name - tests: `a_bridge_without_the_detailed_route_falls_back_to_the_thin_list`, `a_commands_name_matches_the_tag_it_travels_under`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on` and 3 more |
| one contact's info | built | `ContactInfo` -> `GET /user/info` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| a contact's avatar | built | `Avatar` -> `GET /user/avatar` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| block and unblock | built | `Block` -> `POST /user/block`; the fake answers both now - tests: `blocking_and_unblocking_are_two_routes` |
| the blocklist | built | `BlocklistList` - tests: `a_commands_name_matches_the_tag_it_travels_under`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on`, `every_question_and_setting_is_one_the_bridge_knows` |
| a business profile | built | `BusinessProfile` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| your own name and about | built | `ProfileSet` -> `POST /user/pushname`, `POST /user/about` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| your own avatar: see it | built | `ProfileGet` - tests: `a_commands_name_matches_the_tag_it_travels_under`, `a_new_bridge_gets_a_slot_and_a_linked_phone_gets_its_chats`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on` and 1 more |
| your own avatar: change it | built | `ProfileSet` with `ProfileField::Photo` reads the file and calls `set_profile_photo` -> `POST /user/avatar` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| your own avatar: remove it | built | `ProfilePhotoRemove` (new) -> `DELETE /user/avatar`; `your_own_photo_can_be_taken_off` - tests: `your_own_photo_can_be_taken_off` |
| privacy settings: read | built | `PrivacyGet` - tests: `a_commands_name_matches_the_tag_it_travels_under`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on`, `every_question_and_setting_is_one_the_bridge_knows` |
| privacy settings: change | missing | `PrivacySet` answers `Unsupported`; the bridge has no route that writes privacy - tests: `the_refused_commands_say_why` |
| storage and cache | built | `StorageInfo`, `ClearCache` - tests: `a_channel_directory_with_no_name_to_look_for_says_what_it_needs`, `a_commands_name_matches_the_tag_it_travels_under`, `clearing_the_avatar_cache_takes_only_what_joney_wrote`, `events_use_the_spec_names` and 1 more |

## Groups

| feature | state | proof |
| --- | --- | --- |
| create a group | built | `GroupCreate` -> `POST /group` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| a group's info | built | `GroupInfo` -> `GET /group/info` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| the member list | built | `GroupParticipants` - tests: `the_member_list_comes_from_the_participants_route` |
| add, remove, promote, demote | built | `GroupAdd`, `GroupRemove`, `GroupPromote`, `GroupDemote` - tests: `every_question_and_setting_is_one_the_bridge_knows`, `the_three_member_changes_go_to_their_own_routes` |
| invite link, and revoking it | built | `GroupInvite`, `GroupRevokeInvite` - tests: `every_question_and_setting_is_one_the_bridge_knows`, `joining_and_revoking_use_their_own_routes` |
| join from a link | built | `GroupJoin` -> `POST /group/join-with-link` - tests: `joining_and_revoking_use_their_own_routes` |
| see what a link is before joining | built | `GroupInfoFromLink` (new) -> `GET /group/info-from-link` - tests: `a_group_link_is_previewed_before_joining` |
| leave | built | `GroupLeave`; `leaving_a_group_asks_the_leave_route` - tests: `leaving_a_group_asks_the_leave_route` |
| people waiting to join | built | `GroupRequests`, `GroupRequest` - tests: `join_requests_are_listed_and_answered` |
| name, topic, locked, announce-only | built | `GroupSet` with `GroupField`; `a_group_setting_reaches_the_route_it_belongs_to` - tests: `a_group_setting_reaches_the_route_it_belongs_to`, `every_question_and_setting_is_one_the_bridge_knows` |
| who may add members, join approval | built | `GroupSet` with `MemberAddMode`, `JoinApproval` - tests: `a_group_setting_reaches_the_route_it_belongs_to`, `every_question_and_setting_is_one_the_bridge_knows` |
| the group photo | built | `GroupPhoto` -> `POST /group/photo` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| export the member list | built | `GroupExport` -> `GET /group/participants/export`, the bridge's own CSV: the client returns bytes and the daemon writes them under `exports/` and replies with the path - tests: `a_device_and_the_participants_export_are_reachable` |
| every group the account is in | built | `GroupsList` (new) -> `GET /user/my/groups` - tests: `the_group_and_channel_lists_are_read_from_the_bridge` |
| communities: info and link | built | `CommunityInfo`, `CommunityLink` - tests: `the_refused_commands_say_why` |
| unlink a community | refused | `CommunityUnlink` answers `Unsupported` - tests: `the_refused_commands_say_why` |

## Channels

| feature | state | proof |
| --- | --- | --- |
| a channel's info | built | `ChannelInfo` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| create one | built | `ChannelCreate` -> `POST /newsletter/create` - tests: `reconnecting_and_creating_a_channel_are_their_own_routes` |
| follow and unfollow | built | `ChannelFollow` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| mute | built | `ChannelMute` -> `POST /newsletter/{un,}mute` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| its posts | built | `ChannelMessages` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| find channels | built | `ChannelDirectory` - tests: `a_channel_directory_with_no_name_to_look_for_says_what_it_needs`, `a_history_sync_lands_as_a_conversation_and_its_messages_in_order`, `every_question_and_setting_is_one_the_bridge_knows` |
| rename or re-describe one | refused | `ChannelUpdate` answers `Unsupported`, and the bridge has no update route - tests: `the_refused_commands_say_why` |
| live updates: list, take, drop | built | `ChannelLiveUpdates`, `ChannelSubscribeLiveUpdates`, `ChannelUnsubscribeLiveUpdates` (new) - tests: `channel_live_updates_can_be_listed_taken_and_dropped` |
| the counters on posts | built | `ChannelMessageUpdates` (new) -> `GET /newsletter/message-updates` - tests: `channel_live_updates_can_be_listed_taken_and_dropped` |
| a post's media | built | `ChannelDownload` (new), fetched to `channels/` under the media directory - tests: `a_channel_post_file_is_brought_down` |
| the channels you follow | built | `NewslettersList` (new) -> `GET /user/my/newsletters` - tests: `the_group_and_channel_lists_are_read_from_the_bridge` |

## Account and devices

| feature | state | proof |
| --- | --- | --- |
| link a phone | built | `AccountLoginQr`, `AccountLoginCode`; `pairing_fetches_the_qr_the_bridge_links_to` - tests: `a_pairing_code_is_asked_of_the_session_host_rather_than_the_bridge`, `deleting_for_me_takes_the_row_out_of_the_store`, `pairing_fetches_the_qr_the_bridge_links_to` |
| log out | built | `AccountLogout` - tests: `every_question_and_setting_is_one_the_bridge_knows` |
| reconnect | built | `AccountReconnect` - tests: `reconnecting_and_creating_a_channel_are_their_own_routes` |
| list devices | built | `AccountList` -> `GET /devices` - tests: `a_commands_name_matches_the_tag_it_travels_under`, `a_new_bridge_gets_a_slot_and_a_linked_phone_gets_its_chats`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on` |
| remove a device | built | `DeviceRemove { device_id }` -> `DELETE /devices/{id}`; the slot goes and the bridge unlinks the phone - tests: `removing_a_device_is_a_delete` |
| what the bridge can do | built | `BridgeCaps` from `GET /app/info`, which the interface uses to hide what is not there |
| a device's proxy, passkeys, webhook | built | eight routes behind eight commands: `DevicePasskey`, `DevicePasskeyResponse`, `DevicePasskeyConfirm`, `DeviceWebhook`, `DeviceWebhookPatch`, `DeviceProxy`, `DeviceProxySet`, `DeviceProxyCheck`. The answers are JSON because their shape is the bridge's; no screen yet - tests: `the_device_admin_routes_are_reachable` |
| metrics | built | `Diagnostics` -> `GET /metrics` and `GET /app/metrics`. A 404 means this bridge does not serve them: the command answers the half it has and names the half it does not, and never fails - tests: `diagnostics_answers_what_it_has` |

## Calls

| feature | state | proof |
| --- | --- | --- |
| voice and video calls | refused | `CallState`, `CallStart`, `CallAnswer`, `CallReject`, `CallHangup` answer `Unsupported` with the cost written out. The bridge serves `/call/*` when it is built with VoIP on; this side has no call plumbing either way - tests: `a_commands_name_matches_the_tag_it_travels_under`, `events_use_the_spec_names`, `every_error_code_has_the_string_the_interface_branches_on`, `the_refused_commands_say_why` |

## What this table is not

It is not a report against a real phone: the tests behind every row run in the gate, against a fake
bridge, and `docs/coverage-tiers.md` is where the difference is written down. It is also not a design: a row that says built says the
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
