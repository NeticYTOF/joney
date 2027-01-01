# Handover: pinning a message, and keeping one that would disappear

Written 1 January 2027, against `6b43178`. **Neither command exists yet.** The plan
for them is `docs/plan-pin-and-keep.md`, checked against the pinned whatsmeow, and
they go in after the window that compiles the fourteen commits of 1 January. This
page is so the screens can be built against the shapes now rather than after.

It is the same shape as `docs/ui-handover.md`: for each one, what arrives, when, what
it means, and what the interface is expected to do with it. Static, from the code.
Nothing here is drawn, and nothing in `crates/joney-tui` is touched by this
repository's work.

Two rules from the daemon apply to both, and they save the interface work:

- **An event is a real change.** The daemon compares before it writes, so a repeated
  state is silence. A `MessagePinned` or `MessageKept` that arrives is something
  that changed, and the interface never has to work out whether it already knew.
- **A host that cannot serve a command says so in a sentence.** The bridge has no
  route for either of these, so on the bridge host both commands answer with error
  code `Unsupported` and a sentence that names the reason. Show that sentence; do
  not replace it with a generic failure.

## 1. `MessagePinned` - a message was pinned in a chat, or unpinned

**What arrives.** `{ chat_jid, message_id, on: bool, by: String, at: Timestamp }`.
`by` is the jid of whoever pinned it, which matters in a group. `at` is when.

**When it arrives.** After a pin made in this client, and when the phone pins or
unpins something, including from another device. It is not sent on reconnect for
pins that were already there: those come from `ChatGet`, which carries the pinned
message id on the chat row.

**What it means.** A chat has at most one pinned message. A new pin supersedes the
one before it, so `on: true` for a new id means "this one, not the old one".
`on: false` means nothing is pinned now.

**What the interface does.**

- Keep one pinned line at the top of the thread. On `on: true` with a different id,
  replace it; there is no case where two are pinned.
- On `on: false`, take the line away and give the row back to the thread.
- If the pinned id is not in the messages the thread has loaded, the line still
  appears: it says a message is pinned and offers to jump to it, which is the same
  `LoadAround` the date jump uses. Do not draw an empty line, and do not fetch the
  whole gap to fill it.
- If the chat is not the open one, update that chat's row if the list shows a pin
  marker. Do not move the selection or the scroll.
- A pin that arrives while the user is typing is not a reason to touch the composer.

**What the interface sends.** `PinMessage { chat_jid, message_id, on }`. It is a
`Change`, not a `Send`: it does not go to a person and it must not reorder against
messages being sent. There is no optimistic state to draw - the pin is a line at the
top of a chat, and a line that appears when the daemon confirms it is honest. If a
refusal comes back, show its sentence.

## 2. `MessageKept` - a disappearing message was kept, or the keep was undone

**What arrives.** `{ chat_jid, message_id, on: bool }`.

**When it arrives.** After a keep made here, and when the phone keeps or unkeeps one.
A keep that someone else in a group makes does not arrive as this event: the phone
sends it as a message of its own, which arrives as a normal message. That is worth
knowing so nobody expects a group member's keep to change their copy.

**What it means.** This message will not disappear when the chat's timer runs out.
`on: false` undoes that, and the message goes back to disappearing on its timer.

**What the interface does.**

- Mark the row as kept, in the same place and the same weight as the other small
  per-message marks (starred, edited). It is not a tick and it is not a colour: a
  kept message has not been delivered anywhere, it has only stopped counting down.
- If the thread draws a countdown for a disappearing message, a kept row has none.
  On `on: false`, the countdown comes back if the chat is a disappearing one.
- Kept is per message, not per chat. It does not belong in the chat's menu, and a
  kept message can still be deleted, revoked or edited like any other.
- Keeping a message that has already gone is not possible; the daemon will answer
  that the message is not there, and the sentence says so.

**What the interface sends.** `KeepMessage { chat_jid, message_id, on }`, again a
`Change`. Same rule about the refusal sentence.

## What this handover deliberately does not add

No field for a pin's expiry, because WhatsApp's pin has none that the pinned
whatsmeow exposes. No "pinned by" avatar, only the jid. No count of how many times a
message was kept, because that is not something the phone reports per message.

If a screen needs one of those, it is a protocol change and a conversation, not a
guess in the interface: say what the screen needs and it can be added to the
command's reply and to the event, in the same commit as the daemon that fills it.
