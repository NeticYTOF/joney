



The build order is the UI spec's (`docs/ui-spec.md` section 11). This file says
where joney is in it, and what is deliberately not done.

> **On this branch the terminal UI is not the one this document describes.**
> `integrate/themed-tui` is the merged line: the daemon, protocol, store, bridge,
> sidecar and CLI are the agent's, and the TUI is the themed client (themes,
> wallpapers, scenery, `ui/` split). This file describes the agent's own TUI, which
> still lives intact on `work/agent-night` at d095884. Read it as the spec for that
> UI, not as a description of what this branch draws. Anything here that the themed
> client also does - find in a chat, jump to the answered message, the message
> actions menu - was ported into its structure and is listed in PR #1.


Nothing on the "done" list is claimed because it compiles. Each line says how it
was checked.

## Done

**Group management, end to end.** The card reads a group, leaves it, changes who
is in it (add, remove, promote, demote, each after a second press), renames it,
asks for its invite link, and writes its member list to a csv beside the media.
A member change answers the group as the server now reports it, so the card
redraws from the server rather than from what was asked for. On the sidecar the
invite link, the rename, the four rules, the topic and the photo are all
whatsmeow calls: a photo is picked as a file and travels to the sidecar as the
path that was picked. On the bridge the photo is refused with the reason - this
client has no bridge route that sends one - rather than with a claim that it is
not built.

**The workspace.** Six crates plus the sidecar, `cargo test` green on Windows
with rustc 1.98.1. Unit tests cover the protocol's wire shapes, the store's
paging and flag rules, the bridge's event parsing (including the four payload
shapes that are easy to get wrong), the sidecar's frame codec, the config's
defaults, and the UI's sorting, window cap and key handling.

**The bridge client.** REST and websocket against the real v10.9.0 API surface,
read from its own `openapi.yaml` and `webhook-payload.md`. Basic auth,
`X-Device-Id`, the `409`/`429` cases, and the statics fetch for QR images.

**The daemon.** sqlite store with windowed reads, an event fan-out, duplicate
suppression, the local socket on both platforms, and a reconnect loop that
refetches the chat list because the bridge does not replay.

**The session seam.** The daemon talks to `Arc<dyn SessionHost>`, chosen by
`[session] host`. The bridge host and the sidecar host sit behind the same
trait, so the daemon, the store and the UI do not know which one is underneath.
`joney doctor` asks the configured host and prints what it answers.

**The sidecar.** A Go binary holding whatsmeow and its own sqlite store
(pure-Go sqlite, no cgo, because this machine has no gcc). It speaks
length-prefixed JSON frames over a named pipe. Proven end to end on the pipe: a
live 277-character QR arriving from the real unpaired sidecar, a text send, a
media upload, a media download, incoming messages and receipts, history sync
streamed into the store conversation by conversation oldest-first without
holding the sync in memory, and the address book as contacts. A stream-loop test
covers the daemon half against a fake host.

**The line index** (ui-spec 9.1). A message is measured once per width and the
result is cached by message id; the thread lays out only the messages the
viewport touches and scrolls in lines rather than messages. A view that is
scrolled up is anchored to the message at the top, so arriving messages land
below without moving what is being read. Two tests draw the real frame into a
buffer and check exactly that.

**The pairing screen** (ui-spec 10.2). A real sidecar QR string is drawn in half
blocks with the quiet zone a camera needs, the countdown counts, an expired code
is replaced by the next one, and a terminal too small for the code says so
instead of drawing half of it. Proven on a real terminal against a real unpaired
sidecar, not only in a buffer.

**The UI shell.** The frame (rail, list, thread, composer, status bar, banner),
the palette and glyphs from the spec, the chat list with previews and badges, a
thread with grouping-by-sender, ticks, reactions, edited and revoked markers, and
a composer that sends optimistically.

**Pairing.** QR (fetched as a PNG from the bridge's statics, or as a raw string
from the sidecar) and pairing code, through `account_login_qr` /
`account_login_code`.

**Media tiles** (ui-spec 9.1). The sidecar decodes an image to a grid at display
size and the thread draws it in half blocks in rows reserved before the message
is laid out; the width follows the pane in buckets of eight, so a resize asks
again and a scroll does not. The tile frame is base64 on the wire and the Rust
side decodes it; that mismatch was found by running the real binary, which is
why the codec test now asserts the bytes the Go side actually emits.

**Overlays and the cards.** One overlay host with confirm dialogs (unlinking asks
first) and a two-column help list of the keys that work. Group info (ctrl-g),
message info (ctrl-i, with sent and delivered kept apart), starred messages
(ctrl-s, star with `s`), the label chooser (ctrl-b), the settings card (ctrl-p),
diagnostics (ctrl-d), the channel card (ctrl-k), the channels this account
follows, the blocklist (ctrl-x), the status composer (ctrl-t), the new-group card
(ctrl-g with nothing open) and the date box (ctrl-j). Every card says "asking the
server" until an answer arrives and says the refusal in a sentence when one comes
back, rather than drawing an empty version of itself. Each card was checked by
drawing the real frame into a buffer and asserting the text on it.

**Reads the daemon answers today**: labels as a filter over the list, unread
counts with mark-read on open and on arrival, polls (question, options, votes,
who voted, the answer limit), the status audience, the privacy settings and the
blocklist for a sidecar session, what a group says about itself, what a channel
says about itself (including whether it is muted), and a channel's posts.

**Writes the daemon answers today, for a sidecar session**: sending text and
files, following, unfollowing, muting and unmuting a channel, creating a channel,
creating a group, leaving a group, blocking and unblocking a number, changing a
privacy setting, posting a text status, and posting a photo or video status. Each
of these answers with what the server returned rather than with what the key
asked for, so a screen cannot show a change that did not happen. A write that is
hard to take back asks for a second press first - a member change, leaving a
group, a rename, a group's rules or timer, a chat's disappearing timer, deleting
a chat, blocking a number, unlinking, clearing the cache - and a flag that the
same key toggles back (mute, pin, archive, star, unread) does not, because the
second press there would be a press to undo it.

**Sending files** (10.9): a picker that walks the filesystem and an `attach_file`
path that names the media kind, proven through the sidecar's upload. WhatsApp
Web's attach is the same box as a message, so a file waits for its caption: what
is typed goes with it, an empty box sends it with none, escape lets it go, and an
attach stays with the chat it was made in rather than following the person to the
next one. The caption reaches the sidecar's own `Caption` field and the row kept
here carries it as the message's text.

**The limits WhatsApp sets**: a message over 65,536 characters, a caption over
1,024, a text status over 700, a poll question over 255, an answer over 100, a
group name over 100, a group description over 512, an about line over 139, this
account's own name over 25, and a phone number over 15 digits are refused before
anything is sent, with the number in the line and the words left where they were.
Each counts characters rather than bytes, so a message of two-byte characters is
not refused at half its length. The numbers are WhatsApp's published limits rather
than guesses.

**Search** (10.6): the store's full-text index, in the open chat first and across
chats second, with the count of what was searched shown rather than implied.

**Channels** (10.17): what a channel says about itself, the channels this account
follows, a channel's last posts loaded into the store as ordinary messages so the
thread draws them, older posts paged from the server past the oldest one loaded,
follow, unfollow and mute (the mute key reads the account's own state, so it says
unmute when the channel is muted), and creating a channel from the list. A
channel post is a message in a chat whose jid is the channel, so nothing about
the store had to change. Renaming is refused with the real reason: whatsmeow has
no route for it.

**Status posting** (10.18): ctrl-t opens a composer; text posts go to
`status@broadcast` with an optional background colour, and a photo or video
status goes out through the same upload path a file send uses. The audience is
the account's own status privacy, which this client reads and never sets, and
the composer says so. A status font is refused rather than silently ignored.

**Drafts** (3.4): a draft is saved with the chat it was written in when the
thread is left or another chat is opened, comes back when that chat is opened,
and is cleared when the message is sent. Nothing about a draft goes to WhatsApp.

**Jump to date** (ctrl-j): the store answers the window that ends with the last
message of a chosen day, and the thread draws it like any other page. Day-first
dates are refused rather than read as something else.

**Group management**: reading a group (ctrl-g), making one (ctrl-g with nothing
open: a name and the people to add, with WhatsApp's 25-character name limit
enforced here), leaving one (l in the card, after a second press), and adding,
removing, promoting and demoting members through the session host, which answers
with the members the server returned.

**Blocking**: b in the list blocks the chat under the cursor and ctrl-x lists the
numbers this account has blocked, with u to unblock one. Both cards redraw from
the server's own list.

**Voice notes** (10.8): a played receipt is sent by `p` on somebody else's voice
note, or by choosing the row in the actions menu, and the thread's tick says
played rather than repeating the read tick. The sidecar route is whatsmeow's
receipt of type played; a terminal cannot hear a voice note, so the person who
listened is the one who says it, and the key refuses anything that is not
somebody else's voice note.

**The thread says where a message got to.** An own message carries its tick on
its own line (sent, delivered, read, played, or a cross when the send failed),
the header counts messages that arrived below the fold and names G, and a new
message follows the cursor when the cursor was on the newest one.

**Sending again.** A message this account sent that failed carries a cross, and the
actions menu offers `y` on it: the same words go out as a new send and the row that
never went is taken off this device, so the thread does not keep a failed copy next
to the one that worked. A message that did go has no such row, and a failed one with
no words says so rather than sending nothing.

**A message that failed to send** keeps its row, marked failed, instead of
vanishing: the words go back into the box and the conversation keeps the place
where the attempt was.

**The account's own profile** (10.11): the sidecar reads it (the number, the push
name, the about text and how many devices are linked) and the settings card draws
it beside the privacy rules, saying it is asking until the answer arrives.

**Labels**: ctrl-b lists them and filters by one; `n` makes one, `r` renames
the highlighted one, and `d` asks once and deletes on the second press. The list
itself is kept from the label edits WhatsApp sends (the full sync sends one per
label), because no library here has a call that lists labels.

**Editing the about text**: `a` on the settings card puts the about text in the
box, where words are typed in this client. Enter saves it to the account through
the sidecar (`SetStatusMessage`); escape leaves it alone. The box is a message
box again either way.

**Editing a message** now goes through whichever host holds the session. It used
to call the bridge client directly, which meant an edit on a sidecar session went
to a bridge that is not there and failed.

**Disappearing messages** (10.14): `t` in the list opens the four answers
WhatsApp takes (off, 24 hours, 7 days, 90 days), the chosen one goes through the
sidecar to the disappearing-timer route, and the chooser starts on the timer the chat
is on when it knows it.

**A long operation no longer blocks the daemon.** The socket reader used to take
one command at a time and await it before reading the next, so a 2 GB upload froze
every keystroke until it finished. The commands that move a file or decode a
picture are now answered in their own tasks, at most four at a time, and the
reader keeps taking lines: a key pressed during a long send is answered while the
send runs. Everything else is answered in line, so two quick commands still get
their answers in the order they were asked - the order the client relies on. What
is not enforced is order between two long commands that touch the same chat; the
UI sends one at a time, so nothing does that today.

**Pasting.** A paste lands in the box where the caret is, and nowhere else: with
the list focused, or an overlay owning the keyboard, it is ignored rather than
landing in a card's field. A Windows clipboard's carriage returns are dropped and
its newlines are kept, and a paste that would take the message past WhatsApp's
65,536 characters is refused whole with the words already typed left in place.
The client had turned bracketed paste on and then dropped the event, so pasting
did nothing at all.

**Clearing the cache** (10.20): `x` on the diagnostics card asks once and then
deletes the files this device downloaded - photos, videos, voice notes, avatars
and the tiles decoded from them - and says how many files went and how much
space came back. The message store is not a cache and is not touched: a media
folder that holds the store, or is the store's own folder, is refused with the
reason and nothing is deleted. The storage line is asked again afterwards, so it
draws what is on disk now rather than what was there before.

## Next, in order

*Corrected 2026-12-26, from the code rather than from memory. Two of the items
below were already built when this list was written: the group card has the four
rules (locked, announce, join approval, member add mode), the topic, the photo and
join requests, and the daemon routes each of them through the sidecar; and the
sidecar has frames for react, unreact, revoke, poll vote, a played receipt and the
chat flags (pin, mute, archive), with the daemon using them. What is genuinely left
is under "Still open", and the original items are kept below it as they were
written so the history of the list is not lost.*

### Still open

- **Reading a chat's current timer.** For a group it is read and used: `t` asks
  the group and the chooser opens on the timer it is on. whatsmeow reports
  nothing at all for a one-to-one chat, so a linked device is not told what a
  DM's timer is. The chooser now opens on the timer the chat's own row carries
  when this device was told one; a row at zero cannot say whether the timer is
  off or was never reported, so that case still says it was not told rather
  than showing "off".
- **Changes made on the phone.** A group's subject now arrives (whatsmeow's
  `GroupInfo` name change is carried as a conversation frame), and so does
  archiving or unarchiving a chat (`events.Archive`, carried as its own
  `chat_archive` frame so the flag travels without inventing a name), and so does
  marking a whole chat read or unread (`events.MarkChatAsRead`, as a `chat_read`
  frame; a chat marked unread comes back with no count, so the badge says unread
  without a number), and so does clearing a chat (`events.ClearChat`, as a
  `chat_clear` frame carrying the moment it happened - WhatsApp's clear takes
  everything older than that and keeps what came after, so the client deletes
  exactly those rows and names each one to the screen), and so does deleting a
  chat (`events.DeleteChat`, which removes the row and its messages here and tells
  the list to drop it). Every phone-side change in this list is now carried.
- **Channel directory search.** Needs a cursor the sidecar has no route for.
- **Business profiles.** `BusinessProfile` answers unsupported.
- **Poll vote counts.** Not a missing call: the update envelope does arrive
  (`waE2E.PollUpdateMessage`), but the vote inside it is encrypted with the
  poll's message secret, and nothing in this stack decrypts it - whatsmeow has no
  decrypt for a poll vote and no event type for one. The card says it is not told
  the counts rather than drawing zeros. Decrypting it by hand would mean keeping
  every poll's secret and writing the crypto from scratch, untestable without a
  live poll on the real account, so it is not being done.
- **Creating a poll.** Built: `P` in the list composes one a step at a time - the
  question, the answers, how many may be picked, then the whole poll shown back
  before the last enter sends it. The daemon stores the question before sending,
  so a poll that fails stays in the thread marked failed instead of vanishing,
  and the sidecar builds it with whatsmeow's `BuildPollCreation`. The one part no
  test here proves is the send itself: that needs a paired account, and this
  client must not write to the real one.
- **A send the bridge confirms with no message id.** The message really did go,
  so it is kept and shown as sent rather than called a failure, which would invite
  a second try at something that already landed. It cannot be named to WhatsApp
  again, so the message menu drops reply, star, info, react, download, vote,
  played, jump, edit, delete and revoke on that row and says why above the list,
  the thread's own keys say the same, and the daemon writes the reason to its
  log. Copy stays, because it takes the text on screen and names nothing.
  Forward does not: the daemon looks the message up in its store by id, and two
  messages with no id cannot be told apart. Nothing here can recover the id:
  the bridge either names the message or it does not.
- **Communities, channel rename and description, and calls.** Library-limited, as
  the items below say.

### As written before the correction

1. **The rest of group management** (10.15): join requests, the group's other
   settings (locked and announce first: neither the frame nor `SessionGroup`
   carries them today, so the card cannot show them without inventing them;
   whatsmeow's `GroupInfo` has `IsLocked`, `IsAnnounce`,
   `IsJoinApprovalRequired` and `MemberAddMode`, and `SetGroupLocked` /
   `SetGroupAnnounce` take a bool), the rest of them (member-add mode, join
   approval, disappearing, and the topic, which needs the id of the topic it
   replaces), and the group photo
   (buildable: whatsmeow has `SetGroupPhoto`, so this one is a route rather than a
   gap). Reading, creating, leaving, the four member changes, the rename, the
   invite link and the member-list export work today.

   The routes for the rest of it are in the library and were read from it
   rather than recalled: `JoinGroupWithLink`, `GetGroupRequestParticipants`,
   `UpdateGroupRequestParticipants`, `SetGroupLocked`, `SetGroupAnnounce`,
   `SetGroupJoinApprovalMode`, `SetGroupMemberAddMode`, `SetGroupPhoto` and
   `SetGroupTopic`, which needs the id of the topic it replaces and so reads the
   group first. The invite link, the rename and the member-list export are built.
2. **The account profile** (10.11): whatsmeow reads it (`GetUserInfo` on the
   account's own jid), sets the about text and sets the push name through an app-state patch.
   The library functions for those two are `SetStatusMessage` and
   `appstate.BuildSettingPushName`; neither name has a call site in this tree yet,
   so the route is described here and not yet built. Both go out
   on a second press. The account photo has no route, so that row says a linked
   device cannot change it rather than "not built yet".
3. **Label editing**: creating, renaming and deleting labels are built, through
   app-state patches, and the list is kept from the label edits WhatsApp sends.
4. **Communities** (10.16), as far as the library allows: whatsmeow has no
   community API at all, so a community can only be recognised from a group's
   own info, which says whether the group is a parent, the default sub-group, or
   linked to a parent (`IsParent`, `IsDefaultSubGroup`, `LinkedParentJID`).
   `community_info` can therefore answer those facts and the name, and say
   plainly that the member list and the sub-groups are not something a linked
   device is given. `community_link` and `community_unlink` cannot be built on
   this library at all and should say that rather than "not built yet".
5. **Channel directory search**: needs a cursor the sidecar has no route for, so
   it stays refused until whatsmeow grows one.
6. **Calls** (10.19). whatsmeow parses incoming call events and can reject a
   call; real 1:1 audio needs WhatsApp call signalling plus SRTP and DTLS, which
   is weeks to months of work and carries account risk. Declared `unsupported`
   with a sentence until someone decides it is worth that.
7. **Message actions on the sidecar.** Reacting, unreacting, editing, revoking,
   forwarding, polls and voting, pinning, muting and archiving a chat, blocking,
   the profile, privacy and the blocklist all have a sidecar frame, and those
   arms call the session host rather than the bridge: `react_message`,
   `edit_message`, `revoke_message`, `poll_vote`, `chat_flag`, `block`,
   `profile_set`, `profile_get`, `privacy_set`, `blocklist`. This paragraph used
   to say none of them had one and that each reached a bridge client that is not
   running, which was not true of any of these. What is left without a sidecar
   route is avatars and the WhatsApp contact check, which are bridge calls, and
   label association, which neither host has. Pinning, muting and archiving ask
   the host first and move the local row only when it says yes: the row follows
   the account rather than leading it, because a row that moved while WhatsApp
   never heard about it flips back at the next sync. Applying a label is the
   bridge's one label route, which adds a chat to a label and cannot take one
   off, so `label_remove` refuses on both hosts rather than adding the label it
   was asked to take away. None of these actions has a key in the terminal
   either, so the gap is not visible to a person yet: the route and the key
   should land together, one action at a time. Of the protocol's 95 commands, 26
   have no caller anywhere in the terminal: `call_start`, `call_answer`,
   `call_reject`, `call_hangup`, `call_state`, `community_info`,
   `community_link`, `community_unlink`, `label_add`, `label_remove`, `avatar`,
   `contact_list`, `contact_info`, `contact_check`, `load_older`, `chat_get`,
   `business_profile`, `status_list`, `status_privacy`, `channel_update`,
   `group_join`, `group_revoke_invite`, `delete_status`,
   `hello`, `account_login_code`, `account_reconnect`. That list comes from
   comparing the protocol's name arms with the terminal's own `Command::` uses,
   and it is the number a later pass drives down.

## Not doing

- Video playback in the terminal.
- Map tiles for locations.
- WhatsApp's own GIF search: it is not in the bridge.
- Viewing other people's statuses: a linked device is not given them.
- Group voice and video calls: not in the bridge.
- Anything that reads messages with a model.

## Measured on the laptop

Numbers, not adjectives. Every row says what was run and what it cost, and a
claim with no number here is a claim this file does not make. Machine: NitroV15
(Acer Nitro V 15), Windows, release build with `-C debuginfo=0 -C
codegen-units=1`.

| What | How it was measured | Number |
| --- | --- | --- |
| Release binary | `dir target\release\joney.exe` | 13,898,240 bytes (13.25 MiB) |
| The UI, fresh home, 0 chats | the real `joney.exe ui` against a scratch `JONEY_HOME`, working set and private bytes at 8 s | 22.5 MB / 3.6 MB |
| The daemon it started | same run | 23.3 MB / 3.2 MB |
| The UI, a 10k-message thread in the store, thread not opened | same, with the store seeded with 10,000 messages in one chat | 11.3 MB / 3.1 MB |
| The daemon, same store | same run | 12.7 MB / 3.6 MB |
| Both, 20 s idle | second reading of the same two processes | unchanged |
| Store size for 10,000 messages | `dir` on the seeded `joney.sqlite3` | 3,604,480 bytes (about 360 per message) |
| Time to first frame | the real binary with `JONEY_FIRST_FRAME` set, timed from the top of `main` to the first draw, three runs, taken again after the night's edit, label and delete work | 574, 584 and 557 ms (earlier triples on the same machine read 626, 591 and 603; 561, 577 and 616; 587, 592 and 622; and 562 and 566 before that; the spread is the machine under three agents, not the code) |
| Opening a thread: the newest 50 messages of a 10,000-message chat | the `time_window` example on the release build, five reads after one warm read | 0.29 to 0.72 ms per window |
| The UI with that 10,000-message thread open | the real binary in a terminal, thread opened by pressing enter on the row, working set and private bytes before and after | 23.3 to 23.6 MB working set, 3.8 to 4.2 MB private, then flat for 20 s |

The fresh-home row is the larger of the two because that run created the config
and the store and opened sqlite for the first time; the seeded run reused them.
Both are the real binary.

The 10k row is the one that matters: a chat with ten thousand messages costs the
UI nothing while the thread is shut, because the store hands out a window of
`limit + 1` rows (`docs/memory.md`, section 2) and a list row carries only the
one-line preview.

Both numbers that were missing are here now. The thread-open row was taken by
running the real binary in a terminal and pressing enter on the row: the thread
really was open, showing messages 9991 to 9999 of the ten thousand, and the step
is the whole cost of it. The first-frame row comes from one line of
instrumentation in the UI, off unless `JONEY_FIRST_FRAME` is set. It was taken
again on 27 December, after the render and wire work of that night, and came out
at 562 and 566 ms against the 612 and 604 measured before it, so the changes did
not cost startup time. It was taken again on 28 December, after the night that
added the call line and the header's presence and disappearing timer: 561, 577 and
616 ms. It was taken once more after the night that merged the two edit commands and gave a deleted chat its own status: 574, 584 and 557 ms. Every time the run was a real console window on the seeded
home with no sidecar, which is the only way this number means anything: run with
its output redirected the UI has no terminal to draw into, and the number it
reports measures nothing.

The speed row is what the window contract buys: ten thousand messages behind it
and the window still comes back in well under a millisecond, because the store
reads `limit + 1` rows and never the chat. `crates/joney-daemon/examples/` holds
both tools, `seed_store` and `time_window`, so either number can be taken again.

### Rendering at the minimum width

64x16 is the smallest screen the UI draws, and it is where the layout is
tightest. The three panes are measured, not guessed: at 64 columns the rail takes
5, the list gives up its width down to 24, the gutter takes 1, and the thread
keeps the 34 columns it needs. The list never grows past 32, and the gutter
column is empty on every body row above the status line, so the list's text and
the thread's cannot read as one run of text. A test pins all four numbers and the
empty gutter at 64, 72 and 80 columns.

A photo is the one row that can be taller than the pane. The thread reserves
`TILE_ROWS` lines for it whether or not the pixels have arrived, so a late tile
cannot shift the lines under it. Two things follow from that, and both are tested
at 64x16: a picture taller than the pane is drawn from wherever the pane starts
rather than dropped whole, because blank reserved rows with a caption under them
read as a picture that failed to load; and a picture still loading says `[photo]`
on the first reserved row that is visible, for the same reason when the label
above it has scrolled away.

## Testing posture

No WhatsApp account has been paired to this repo, ever. So no real chat list, no
real send, no real receipt and no real history sync has been exercised. What is
proven is the machinery around that: the pipe carries real frames from the real
sidecar, and everything above the frame boundary is covered by tests against a
fake host and a fake bridge, and by drawing real frames into buffers and reading
the pixels back.

A test also drives every channel command, and the status post, through the
daemon's own handler and requires the answer to come from the session host. That
test exists because a command arm placed behind a catch-all answered
`unsupported` for two commits while the route underneath it was built and the
compiler's only sign was an unreachable-pattern warning.

The one thing that must never happen in a test is a write to a real account.
Any live check runs against a bridge instance with a throwaway slot, and a send
goes to a number that is not anyone's. Pairing needs one scan of a phone; until
that happens, `joney doctor` is the honest answer about what is reachable.