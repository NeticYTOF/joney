# The seven events nothing draws: what a screen should do with each

The daemon emits all seven of these today and no screen reads one. For each: the payload, the function
that emits it, one line on what the screen should do when it arrives, and one line on what it should do
when it never does.

The second line matters more than it looks. Every event here is emitted only while the daemon is
running and connected to the bridge, so anything that happened while it was down produces nothing at
all. That is why each "never" line names a read command rather than a retry: the event is the news,
the command is the truth.

## `GroupParticipantsChanged { group_jid, added, removed, promoted, demoted }`

Emitted in `link.rs` from `BridgeEvent::GroupParticipants`. The bridge sends one action per event, so
exactly one of the four lists is ever non-empty - the screen should not wait for a second list to fill.

**Arrives:** if it is the open group, apply the delta to the member list and add a system line
("Rahul added Priya"); if it is not, leave the row alone.
**Never:** the member list must be re-read with `GroupParticipants` when the group is opened. The event
is a delta, not the truth, and a change made from the phone while the daemon was down sends no delta.

## `GroupInfoChanged { group_jid, fields }`

Emitted after the daemon re-reads the chat from the bridge; on success the fresh row arrives as
`ChatUpsert` just before it, and on failure a warn `Notice` arrives instead.

**Arrives:** the data has already arrived in `ChatUpsert`. This event's job is to say *what* changed, so
the screen can write "the subject changed" instead of letting the name shift under the cursor.
**Never:** the new name or topic still lands through `ChatUpsert`. Nothing is lost except the
explanation.

## `LabelChanged { labels }`

Emitted by `refresh_labels` after the whole set has been re-read and stored; if the store refused it, a
warn `Notice` accompanies it.

**Arrives:** replace the label set wholesale - it is the full list, not a delta - and repaint chips.
**Never:** `LabelsList` is the read at start. Without the event, a label made on the phone stays
invisible until the next start.

## `NewsletterUpdate { jid, kind }`

Emitted by `newsletter()`, with `kind` one of `Message`, `Joined`, `Left`, `Mute`.

**Arrives:** `Message` bumps the channel row if that channel is not open; `Joined` and `Left` add or
remove the row; `Mute` sets the muted mark.
**Never:** the channel list is a snapshot from start; `ChannelDirectory` is the re-read.

## `CallOffer { call_id, from_jid, group_jid }`

Emitted from `BridgeEvent::CallOffer`.

**Arrives:** this is the one event here where silence costs the user something they would notice. An
incoming call nothing draws is a call they never see. The minimum is a persistent banner with the
caller and one key that rejects it.
**Never:** nothing to do - but the daemon keeps no record of a call that rang while it was down, so a
call log cannot be built from events alone.

## `CallState { call_id, state }`

Emitted by `call_state()` with `"accepted"` or `"rejected"`, and on terminate.

**Arrives:** update the banner for that `call_id`, then clear it.
**Never:** the banner must time out on its own. This is the one event whose absence hangs a screen
forever, and the fix is a clock, not a retry.

## `SendQueued { client_id, chat_jid }`

Emitted in four arms of `commands.rs`: `SendText`, `SendMedia` (both the sidecar and the bridge path),
and `SendPoll`. It fires before the send is attempted, and it fires even when the optimistic row could
not be stored - that failure is a log line, not a different event.

**Arrives:** match `client_id` to the row the screen drew as pending and keep it pending. It is not
proof of delivery, and not even proof of durability.
**Never:** `SendResult` alone is the outcome. A message with neither can only be resolved by the
screen's own timeout.

## `QueueDepth`

Declared in the protocol, emitted by nothing, read by nothing. A queue indicator would have to be
invented by the client from its own in-flight sends, which is exactly the client-side guess the
protocol is supposed to make unnecessary. If the daemon ever has a real number, it emits this; until
then the screen should draw nothing.
