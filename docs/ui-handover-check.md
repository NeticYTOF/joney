# The handover docs, checked against the client that consumes them

Read-only pass over `crates/joney-tui` (31 files, 11,934 lines), against `docs/ui-handover.md` and
the protocol. Nothing here was changed in the interface.

## `docs/ui-handover.md` holds up

Its list of **seven events the daemon sends that the interface does not read** is exactly right:
`CallOffer`, `CallState`, `GroupInfoChanged`, `GroupParticipantsChanged`, `LabelChanged`,
`NewsletterUpdate`, `SendQueued`. Re-made independently by collecting every `Event` variant, every
`Event::X` named outside `joney-tui`, and every `Event::X` named inside it, the difference is those
seven plus `QueueDepth` - and `QueueDepth` is in the doc's "also found" section, correctly described
as neither emitted nor read. The daemon emits it nowhere: it appears only as a variant declaration
and as a string in the name test.

So the doc's method and its result both survive a second run, which is more than most docs manage.

## What the interface actually expects, and one place it expects something that cannot be true

The interface names **32 commands** and **19 protocol events** (the rest of the names it uses are
crossterm's: `Key`, `Mouse`, `Resize`, `Paste`, `FocusGained`, `FocusLost`). It sends nothing the
daemon refuses: the four `Unsupported` commands - `CallStart`, `CallState`, `PrivacySet`,
`ChannelUpdate` - are not among them.

The one expectation that cannot be met is `Chat.unread`. `app.rs` uses it as the authoritative
answer to "is there anything unread here" - the filter at `666`, the title count at `698`, the open
chat at `1357`, the popup label at `277`, and the sidebar's badge at `168-210` - and the daemon
cannot fill it honestly: a session host that reports no count has to become `false`, which is the
calmest possible reading of the least known fact. `docs/ui-brief-unread.md` is the change that fixes
it, and it needs the interface to move first.

## The mirror list nobody has written down: 64 commands the interface never sends

`docs/ui-handover.md` lists what the daemon says that nobody reads. The other direction has not been
written down, and it is larger: **65 of the 96 commands are never sent by the interface.** Grouped:

- **Groups (12):** `GroupParticipants`, `GroupAdd`, `GroupRemove`, `GroupPromote`, `GroupDemote`,
  `GroupSet`, `GroupInvite`, `GroupRevokeInvite`, `GroupJoin`, `GroupLeave`, `GroupRequests`,
  `GroupRequest`, `GroupCreate`, `GroupExportParticipants`, `GroupPhoto`.
- **Labels (5):** `LabelsList`, `LabelCreate`, `LabelRename`, `LabelDelete`, `LabelAdd`,
  `LabelRemove`.
- **Channels (7):** `ChannelInfo`, `ChannelCreate`, `ChannelUpdate`, `ChannelFollow`, `ChannelMute`,
  `ChannelMessages`, `ChannelDirectory`.
- **Calls (4):** `CallStart`, `CallAnswer`, `CallReject`, `CallHangup` - all four refuse today, so
  their absence costs nothing.
- **Profile and privacy (4):** `ProfileGet`, `ProfileSet`, `PrivacyGet`, `PrivacySet`.
- **Community (3):** `CommunityInfo`, `CommunityLink`, `CommunityUnlink`.
- **Status (2):** `SendStatus`, `DeleteStatus`, `StatusList`, `StatusPrivacy`.
- **Single commands:** `ChatGet`, `SendPoll`, `MarkPlayed`, `Typing`, `Disappearing`, `ContactInfo`,
  `ContactCheck`, `Avatar`, `Block`, `BlocklistList`, `BusinessProfile`, `MessageInfo`, `StarredList`,
  `SearchAll`, `LoadAround`, `StorageInfo`, `ClearCache`, `AccountLogout`, `AccountReconnect`,
  `Hello`.

Some of those are deliberate: calls refuse, and a terminal has no way to show a photo. Others are
features the daemon serves completely and no screen reaches - `StarredList` and `SearchAll` are the
two that stand out, because the daemon computes and answers them and a person using the interface
has no way to ask.

**This list is not a work order.** It is the mirror of the handover doc, written down so the next
sweep does not have to re-derive it: when the interface starts sending one, it drops off; when a
command is added to the daemon with no screen behind it, it appears here.
