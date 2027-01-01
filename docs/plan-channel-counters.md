# joney: a channel's counters are available, and nothing asks for them

1 January 2027, against `b1f5dac`. A plan. Reading the coverage table's "unsupported by bridge"
rows against the bridge's own route list turned up no work in three of them and one thing worth
building in a fourth.

## What is true today

`Event::NewsletterUpdate` carries the channel's jid and a `kind` (a post, a join, a leave, a
mute) and nothing else, because the webhook frame carries nothing else: `joney-bridge/src/events.rs:252-262`
reads `newsletter_id` out of the payload and drops the name, the description, the role, the mute
state and the posts. That is why the three counter fields that used to sit on the event were
removed in `f5668f6` rather than left looking like data that might arrive.

## What the bridge actually offers

Two routes the client does not know about:

- `GET /newsletter/message-updates` - the counters for a channel's posts after a given server id.
- `GET|POST|DELETE /newsletter/live-updates` - a subscription; while it is active the bridge sends
  `newsletter.message` webhooks carrying the posts and their counters.

`crates/joney-bridge/src/client.rs` has six newsletter methods - info, create, follow, mute,
messages, directory - and neither of these. So the counters are not lost to the bridge. Nobody has
asked for them.

## The decision to make first

**Subscribe, or poll.**

- **Subscribe** (`live-updates`): the bridge pushes, so a channel's badge moves while joney is
  idle. The cost is state: the bridge keeps subscriptions in memory and says so ("subscribe again
  after a server restart"), so joney has to re-subscribe on every reconnect, for every followed
  channel, and has to remember which ones it subscribed to. That is a new piece of state that can
  go wrong silently, which is the class of bug this week has been about.
- **Poll** (`message-updates`): ask when a channel is open on screen, and when a channel row is
  being drawn in the list. No server-side state, nothing to re-establish, and the cost falls only
  when somebody is looking.

**Recommendation: poll, and only when a channel is open.** A channel is not a chat that arrives
with messages in it; the person opens it to read it. The list's last-post line can stay still until
then, which is what it does today. Live updates are worth adding the day a badge has to move while
the app sits idle, and that is a different, larger decision.

## The work, if the poll is taken

1. `client.rs`: `channel_updates(&self, id, after: u64) -> Result<ChannelUpdates>`, over
   `GET /newsletter/message-updates`. The model needs `server_id`, the counters and the post ids.
2. `commands.rs`: the channel-posts command asks for updates after the newest post it already has,
   and stores the counters onto the rows it holds. A post whose id is not in the store is dropped,
   not invented.
3. `joney-protocol`: `ChannelPost` gains the three counters, so the interface can draw them. That
   is a protocol change and belongs in the same commit as the client method that fills it.
4. Tests: the fake bridge in `crates/joney-daemon/tests/bridge.rs` gets a route that refuses an
   unknown `after`, and a test that a channel's counters land on the right post and that an unknown
   post is not created.

## What this is not

It is not `NewsletterUpdate` getting its fields back. The event says what happened; the counters
come from a route that has to be asked. If live updates are ever wired, then the event can carry
them and the fields come back - with something to put in them.
