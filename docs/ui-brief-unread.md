# Brief: `Chat.unread` and what the badge shows when nobody knows

For the interface side. One decision, about ten read sites, no protocol surprise: the field that is
going away is the one that cannot say "unknown", and the count beside it already can.

## What changes

`joney_protocol::Chat` loses `unread: bool`. `unread_count: Option<u32>` stays exactly as it is and
becomes the only answer to "is there anything unread here":

- `Some(0)` - read. Nothing unread.
- `Some(n)` - `n` unread.
- `None` - **nobody knows.** The host did not report a count.

That is the whole change on the wire. `Event::ChatFlagChanged` already carries
`unread: Option<bool>` and `unread_count: Option<Option<u32>>`, so the event is unchanged; only the
`Chat` struct loses a field.

## Why

`chat_from_session` maps a host that reports no count to `unread: false` today, because a bool has
nowhere to put "unknown". So a chat whose unread state was never reported draws as read - the calmest
possible reading of the least known fact. The count already carries `None` correctly; the bool is
only the count with the information squeezed out of it.

## The read sites, as they stand

`crates/joney-tui/src/app.rs`
- `388` `std::mem::take(&mut open.unread)` - opening a chat takes the flag.
- `486-492` the `ChatFlagChanged` arm merges `unread` and `unread_count` into the chat row.
- `666` `Filter::Unread` - `c.unread || open`.
- `698` the unread count for the title.
- `703` "does this chat have anything unread".
- `1357` a `c.unread` check on the open chat.
- `1552` builds a chat with `unread_count: None`.

`crates/joney-tui/src/demo.rs`
- `52` seeds demo chats from a number.
- `178-179` the demo's own `MarkRead` / `MarkUnread` handlers.
- `253-254` the demo's `ChatFlagChanged` emitter.

`crates/joney-tui/src/popup.rs`
- `277` the row label: "Mark as read" or "Mark as unread".

`crates/joney-tui/src/ui/side.rs`
- `56` the count of unread chats in the sidebar.
- `168` `Token::Accent` when unread.
- `171` the "loud" motion token.
- `173`, `182` the badge's own drawing.
- `183`, `188` the number inside the badge, from `unread_count.unwrap_or(0)`.
- `210` the preview's text colour.

## What the badge should show

Three states, and the third is the one that needs a decision rather than a port:

1. **Read** - `Some(0)`. No badge, muted preview, "Mark as unread" in the popup.
2. **Unread, counted** - `Some(n)`. Today's badge with `n` in it.
3. **Unknown** - `None`. Not a zero badge and not nothing: something that says the count is not
   known. Two options that fit the existing tokens: the accent dot with no number, or the number
   replaced by a dash. Either is honest; a `0` is not, and silence is not either, because silence
   means read everywhere else in this interface.

The filter at `app.rs:666` needs the same rule: an unknown chat should be *in* the unread filter
only if you decide unknown counts as possibly-unread. Recommendation: yes, include it - a person
filtering for unread wants to see the chat they cannot get an answer about - and let the badge's
dash say why it is there.

## What this side has already done

`docs/plan-zero-means-unknown.md`. The daemon now sends `None` where it used to send a zero for
`DaemonStatus`'s two counts, refuses a contact list it could not read, and logs the rest. `Chat.unread`
is the only item in that plan still open, and it is open because it needs this file.

## Order

The interface change lands first or at the same time; the protocol field comes out in the same commit
as the last read site. If the field comes out first, `joney-tui` stops compiling and the 4am gate
goes red on a crate this side cannot fix.
