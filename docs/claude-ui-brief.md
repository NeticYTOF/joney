# Joney's interface: a brief for whoever builds it

This is the instruction sheet for rebuilding Joney's terminal UI from scratch. It
is derived from `docs/ui-spec.md` (version 1.1, 24 December 2026) and from the
frames the client draws today. Every claim here carries the spec section it comes
from, so a disagreement can be settled by reading the source rather than by
arguing with this file.

Read the spec itself before writing code. This brief is the map; the spec is the
country.

---

## 1. What you are building

Joney is a WhatsApp client that runs in a terminal: Rust, ratatui, a Rust backend
that owns the store and the command surface, and a small Go sidecar that holds the
WhatsApp session (spec §1).

The UI is one of three pieces and it owns the least: it renders state, takes keys,
and sends commands. It owns no network code, no persistence beyond drafts and view
state, and no decoding beyond what §9 allows. If the UI needs a field, the field is
in §2; if it is not in §2, the UI does not get it.

Four constraints, stated once (spec §1, §9):

- **Low memory.** Idle under 45 MB resident; a chat with 5,000 messages loaded
  under 120 MB.
- **Fast.** A keypress produces a frame in under 16 ms. A cached chat opens in
  under 150 ms, an uncached one in under 400 ms.
- **Lazy.** Only what is on screen is rendered, decoded or fetched.
- **Everything WhatsApp Web has**, except what a linked device cannot do — §3.2,
  and the gap list in section 12 below.

**Before you start, know which UI the spec describes.** The spec's own header
says it: `docs/ui-spec.md` describes the first terminal UI, which lives on
`work/agent-night` at `d095884`. The branch `integrate/themed-tui` draws a
different one — themes, wallpapers, scenery, a split `ui/`. Anything the themed
client also does was ported into its structure, and the port is listed in PR #1.
This brief covers both and says where they part; the places they part are the
decisions in section 13.

---

## 2. The surface: panes, focus, resizing (spec §5)

The spec's frame is four panes and a status bar:

```
┌────┬──────────────────┬────────────────────────────────────┬──────────────────┐
│rail│ list             │ thread                             │ info             │
│ 5  │ 32 (24..48)      │ flex, min 34                       │ 34 (28..44)      │
└────┴──────────────────┴────────────────────────────────────┴──────────────────┘
 status bar: 1 row, spans everything
 banner (only when offline/reconnecting): 1 row above the status bar
```

- **Rail**, 5 columns: chats, channels, calls, settings, account tile at the
  bottom. The active item is `accent` with a one-column `accent` bar to its left.
- **List**, 32 columns by default, resizable 24 to 48.
- **Thread** takes the rest, never narrower than 34.
- **Info**, 34 columns, 28 to 44, hidden by default.
- **Status bar** is always the bottom row: connection state and the single
  activity announcement on the left, transient hints in the middle, the clock on
  the right.
- **Banner** only for a state that outlives a toast: offline, reconnecting,
  logged out, restricted.

What exists at each width, in the order things collapse (spec §5.2):

| Width | What is shown |
|---|---|
| ≥ 132 | all four panes |
| 110–131 | info becomes an overlay drawer over the thread |
| 96–109 | rail collapses to 3 columns, glyphs only |
| 80–95 | rail hides; list 28; `Ctrl-1`..`Ctrl-4` switch the list's content |
| 64–79 | list and thread stack, one at a time, `Enter` pushes and `Esc` pops |
| < 64 or height < 16 | one line: `Joney needs at least 64x16. Now 58x14.` |

Focus is a single pane at a time, shown by `accent` on its active element and a
one-column marker on its left edge. `Tab` and `Shift-Tab` cycle the panes that
exist. `Ctrl-Left` / `Ctrl-Right` resize list and info by two columns; widths
persist and are clamped on every resize (spec §5.3–5.4).

**What the branch draws instead:** no rail, no info pane. Two panes, the chat list
and the thread, with a koi wallpaper behind both and every secondary surface drawn
as a centred card over them. The frames in section 10 are all from that client.

---

## 3. The inks, and what each one means (spec §4.2)

Truecolor with a 256-colour fallback.

| Token | Hex | 256 | Means |
|---|---|---|---|
| `ground` | `#0b0b0c` | 232 | app background, the gutters between panes |
| `panel` | `#121214` | 233 | list and thread background |
| `raised` | `#1a1a1d` | 234 | overlays, the selected row |
| `line` | `#2a2a2e` | 236 | overlay borders, dividers |
| `text` | `#e6e6e6` | 255 | primary text |
| `dim` | `#8a8a90` | 245 | timestamps, secondary text, metadata |
| `faint` | `#5a5a60` | 240 | placeholders, disabled |
| `accent` | `#ff8a3d` | 209 | focus, unread, the active filter, your own name |
| `accent_dim` | `#a3552a` | 130 | accent on an unfocused pane |
| `danger` | `#ff5c5c` | 203 | destructive actions, errors |
| `warn` | `#f2c14e` | 221 | offline, reconnecting, pacing |
| `ok` | `#57c98a` | 114 | connected, sent |
| `bubble_self` | `#16161a` | 235 | behind your own messages |

Rules that matter more than the values (spec §4.1–4.2):

- **One accent.** It marks the focused thing, the unread thing and the active
  filter. Nothing else is orange.
- **No gradients, no shadows, no rounded cards.** The design is alignment, spacing
  and the weight of colour.
- **Never colour text by sender.** In a group your name is `accent` and everyone
  else's is `text` bold; a message body never changes colour.
- **No emoji in chrome.** Emoji are double-width and break alignment; they belong
  inside message bodies, reactions and the picker, where width is computed with a
  real East Asian width table.

**What the branch draws instead:** a theme system. `crates/joney-tui/src/themes.rs`
defines `THEMES` and a `Skin` of seventeen colours (`paper`, `side`, `panel`,
`hover`, `select`, `line`, `text`, `dim`, `faint`, `accent`, `on_accent`,
`theirs`, `mine`, `read`, `good`, `warn`, `bad`) plus four wallpaper `paints`, and every card
takes its colours from the `Skin` the frame is drawn with. The default theme is
the koi one, and the wallpaper is drawn from `paints`. Spec §4.1 says "no
gradients and no themes"; the branch has both. That is a decision to settle, not a
detail to copy (section 13).

---

## 4. Glyphs, spacing, time, width (spec §4.3–4.6)

Single-width glyphs only. The allowed chrome set:

```
● online   ○ offline   ◐ away    ✓ sent   ✓✓ delivered/read   ▶ playing
⏸ paused   ■ stop     ↓ download  ⇡ upload  ⟳ in progress
▁▂▃▄▅ waveform  │ quote bar  ┄ divider  • unread dot  ‹ › collapse
+ add  ⚑ pin (info pane only)  @ mention  # channel  ▸ group
```

Overlay frames use `┌ ┐ └ ┘ ─ │ ├ ┤`, one cell thick, in `line`.

- One blank column of `ground` between panes, no inner padding on lists; a row
  starts at column 1 of its pane.
- Overlays keep one blank row inside the frame on every side. Content never
  touches a border.
- **12-hour clock, always**: `9:41 pm`, never `21:41`. The chat row's label ladder
  is `9:41 pm` today, `Yesterday`, the weekday from two to six days back, `22/12`
  this year, `22/12/25` beyond. The thread's divider is `Today`, `Yesterday`, the
  weekday, then `22/12/2025`.
- All layout arithmetic in display columns, not bytes or chars; truncate with `…`
  at a grapheme boundary.

---

## 5. The key model (spec §8)

Priority, first match wins:

1. **A modal overlay** owns every key except `Ctrl-Q`.
2. **Text capture**: while the composer or a search field has focus, printable keys
   insert text; `Esc` leaves capture.
3. **Pane-local bindings** for the focused pane.
4. **Global bindings.**

Two consequences: no global binding is a bare printable character except `Esc`,
`Tab` and `?`; and there is no letter type-ahead in the chat list, because `q`
quits. Jumping by name is `/` (filter) or `Ctrl-K` (quick switch), both instant and
local.

**Global:** `Esc` back one level (never quits) · `Tab`/`Shift-Tab` panes ·
`Ctrl-Q` quit (confirm only if a draft or a queue exists) · `Ctrl-K` quick switch ·
`Ctrl-F` search in the current context · `Ctrl-Shift-F` global search · `Ctrl-N` new
chat by number · `Ctrl-R` retry the last failed thing or reconnect · `Ctrl-J` jump
to a date or message · `Ctrl-L` diagnostics · `Ctrl-,` settings · `Ctrl-1`..`Ctrl-4`
rail sections · `Ctrl-Left`/`Ctrl-Right` resize · `?` keyboard help, generated from
the same table the app uses · `Ctrl-C` copy.

**Chat list:** `j`/`k` move · `Ctrl-D`/`Ctrl-U` half page · `g`/`G` first/last ·
`Enter` open · `/` or `Ctrl-F` filter · `1`..`5` All/Unread/Groups/Favourites/Labels
· `p` pin · `m` mute menu · `a` archive · `u` unread · `Shift-U` read · `l` labels ·
`i` info · `Delete` delete chat.

**Thread:** `j`/`k` move the message cursor · `Ctrl-D`/`Ctrl-U` half page · `g`/`G`
oldest/newest · `PageUp` at the top loads older · `Enter` opens what the message is
· `r` reply · `e` react (`Ctrl-E` full picker) · `f` forward · `s` star · `E` edit
within fifteen minutes · `d` delete menu · `i` message info · `o` open in the OS · `y`
copy · `Ctrl-J` jump to date.

**Composer:** `Enter` sends · `Ctrl-J` newline · `Esc` cancels the reply context,
else leaves the composer keeping the draft · `Ctrl-E`/`Ctrl-S`/`Ctrl-G` emoji,
sticker, GIF · `Ctrl-O` attach · `Ctrl-R` voice note · `Ctrl-V` paste · `Up` when
empty edits your last message · `@` mention, `:` emoji by shortcode.

**Forbidden:** do not bind `Ctrl-Z`, `Ctrl-S` outside the composer, `Ctrl-D`
outside lists, or bare letters in the thread beyond the table. No vim command line.
Nothing requires a mouse, ever.

---

## 6. Announce state once (spec §6)

A widget never renders its own loading or error state. There is one status line,
one banner and one toast stack, and everything reports into them.

- **Loading** lives in the status bar's left slot and nowhere else. No skeleton, no
  spinner inside a pane.
- **Empty** is drawn inside the pane, centred, with one hint line naming the key
  that fixes it.
- **Error** is a toast plus eight seconds of `danger` in the status bar. The pane
  keeps what it had; it never blanks on error.
- **Offline / reconnecting / logged out** are banner states; cached content stays
  readable and the composer keeps accepting text.
- One announcement per cause: three failed chats say `couldn't load 3 chats` once.
- The toast stack is three deep, one line each, four seconds, bottom-right of the
  list pane, `raised` background.

---

## 7. Overlays, dialogs, toasts (spec §7)

- **One overlay at a time**; a confirmation may stack over its parent, and is the
  only one allowed to.
- Overlays are centred, framed in `line`, `raised` background, sized as a fraction
  of the terminal with a minimum and a maximum that each screen states.
- The pane behind dims to `dim` and `accent_dim`, does not scroll and takes no keys.
- `Esc` closes any overlay. No overlay needs a mouse.
- Types: **picker** (grid or list, search line on top), **prompt** (label, input,
  hint), **confirm** (question, the consequence in `dim`, two buttons), **menu**
  (unframed list anchored at the row), **viewer** (full screen minus the status
  bar), **call** (a band at the top of the frame, not modal).
- Confirmations are required for anything destructive or sent on someone else's
  behalf: revoke, delete for me, delete chat, leave group, remove member, demote,
  block, clear history, log out an account, delete a device slot. Each names the
  object and the consequence in the user's own terms.

---

## 8. The screens

One line each, with the spec section that owns it. The built column is §10.36, as
of 31 December; "ported" means it exists in the themed client in the themed
client's own shape.

| Surface | Spec | What it is |
|---|---|---|
| Boot and connect | 10.1 | the first seconds, before there is a chat list |
| Pairing and login | 10.2 | QR or phone-number pairing, the code as text |
| Accounts | 10.3 | Joney's own accounts, explicitly not the phone's device list |
| Chat list | 10.4 | the home screen; two-line rows, kind glyph, time column, preview, badge |
| Conversation | 10.5 | header, day dividers, message head rows, bodies by kind, quotes, reactions |
| Search | 10.6 | find in the open chat, and search across everything stored |
| Composer | 10.7 | input, reply bar, hint line, send is optimistic |
| Emoji, sticker, GIF | 10.8 | pickers, single-width grid |
| Attach and file browser | 10.9 | choose a file to send |
| Voice notes | 10.10 | record, waveform, play |
| Media viewer | 10.11 | full-screen image or document |
| Message actions, message info | 10.12 | the menu, and what happened to one message |
| Polls | 10.13 | create, vote, results |
| Contact info | 10.14 | who this chat is with |
| Group info, group admin | 10.15, 10.16 | members, rules, join requests, invite link |
| Communities | 10.17 | read-only: parent, announcement group, sub-groups |
| Channels, owning a channel | 10.18, 10.19 | directory, posts, counters, create and edit |
| Status | 10.20 | post text or media, delete; no list of other people's |
| Calls | 10.21 | declared and visibly unsupported |
| Settings, profile, privacy | 10.22–10.24 | the account's own settings, and what a linked device may change |
| Labels | 10.25 | create, rename, recolour, delete, filter by |
| Starred and archived | 10.26 | two lists |
| Diagnostics | 10.27 | what this terminal knows about itself |
| Keyboard help | 10.28 | every binding for the current context, generated from the dispatcher |
| New group, composing a poll, blocked numbers, disappearing messages, forwarding, jump to a date | 10.29–10.35 | the built smaller surfaces |

Two screens carry a rule worth repeating: **a channel's posts are asked of the
server, not of the store**, so an empty channel offers `enter  load the last posts`
rather than an empty thread; and **a message's own receipt** is the only receipt it
shows — an incoming message carries no tick, whatever the message above it says.

---

## 9. The frame sizes, and what each frame must show

`cargo run --example frames -p joney-tui` draws every card into a plain buffer with
a fixture app — no daemon, no session — and prints each frame with its size. The
fixtures live in `crates/joney-tui/src/shots.rs`, so the example and the ink test
(`tests/skin.rs`) shoot the same screens. The frames are how a layout change is
judged without a live account.

| Card | Frame | The frame must show |
|---|---|---|
| Starred | 100x26 | the count in the border, each hit as chat name then message, `[photo]` where a picture came with no caption, the key line |
| Blocked | 100x24 | numbers as `+91 90000 00018`, never a wire address, `u unblock · esc close` |
| Disappearing | 100x24 | the chat's name in the title, off, 24 hours, 7 days, 90 days, the current one marked `now` |
| Labels | 100x24 | `filter the list by label`, all chats, each label with a dot in its own colour, `n new · r rename · d delete` |
| Message info | 100x26 | sender and time, the receipt word, starred and edited, a rule, the message |
| Settings | 100x28 | the number as `+91 98765 43210`, name, about, devices, a rule, six privacy rows, two key lines that fit 52 columns |
| Diagnostics | 100x26 | daemon version and socket, session, messages and chats stored, events since start, database and media sizes, the clear key |
| Channels | 100x24 | each channel with its follower count and the key line |
| A channel's card | 100x26 | followers, a rule, the description, `enter load the last posts`, `f follow · u unfollow · m mute`, the invite code |
| Contact info | 100x24 | name, the number in the same shape as settings, a rule, then `m message · b block`, `y copy · x clear · l labels`, `esc closes`, all inside 34 columns |
| Posting a status | 100x24 | where a status goes, what has been typed, `enter post · esc cancel`, `ctrl-a attach a photo or a video` |
| Composing a poll | 100x24 | the composer line, `poll to Rachael · answer 1: yes · enter adds…`, drawn in the composer rather than in a card |
| Forward, two marked | 100x26 | `Forward to · 2 marked` in the title, a search row, each chosen chat marked, `↑↓ choose  Enter do it   Esc close` |

The example prints text only, so a frame proves layout, borders, glyphs and
wrapping. The inks are proved by `tests/skin.rs`, which draws each card with the
app's own skin and fails on any cell whose ink or ground is not one of that skin's
colours. A label's own colour is the account's data, not the skin's, and is the one
allowed exception.

---

## 10. Decided

From the spec's "Decided, not yet done" and from what has been done since:

- **One of the two forward pickers goes.** `Popup::forward` in `popup.rs` is the
  one that runs; `forward.rs` was the duplicate and has been deleted.
- **`actions.rs` goes.** The message menu that draws lives in `popup.rs`;
  `actions.rs` held a second, unmounted copy of the same list. Deleted.
- **A card's colours come from the skin, not from a palette.** The palette the
  first cards were written against no longer exists; every card takes a `&Skin`.
- **No line index in the thread.** It is drawn straight from `lay`. If a long page
  is ever measured slow, the index gets rebuilt on `lay` then, with the measurement
  attached.

---

## 11. Open

These are the questions a builder must not answer by guessing:

- **Which layout is the target** — the spec's four panes with a rail and an info
  pane (§5), or the branch's two panes with a wallpaper and cards over them.
- **Themes or one palette** — §4.1 says one dark palette and no theme system; the
  branch has `THEMES`, a `Skin` per theme, wallpapers and scenery.
- **In-conversation search** — §10.6 says in one paragraph that both modes are
  built and in the next that the in-conversation mode is not built. The branch has
  the search card; a `Ctrl-F` find line with `n`/`N` and a highlight does not exist.
- **`Ctrl-J`** — §8.2 gives it to "jump to date or message", §8.5 gives it to
  "newline" inside the composer. The ported jump box takes `Ctrl-J` in a thread; the
  composer's newline is unbound.
- **Jump to a date** and **poll voting with more than one answer** are written and
  mounted on the branch but not yet gated, so their behaviour is a plan rather than
  a fact.
- §12.2 of the spec carries the open questions for whoever builds the backend;
  they are not repeated here.

---

## 12. The daemon gaps

Keys are advertised only where the daemon can answer them. These come back
`Unsupported`, with the daemon's own reason (spec §3.2 and the gap section):

- **Communities** — `community_info` is refused: communities are read-only by
  nature on a linked device and reading them is not built. No key advertises it.
- **Calls** — every call command is refused, so the contact card has no `c` and the
  chat menu offers no call.
- **Other people's statuses** — `status_list` is refused on a linked device, so the
  status screen posts and never lists anyone else's.
- **A status's audience** — the composer says nothing about who will see a post,
  because the audience is the phone's status privacy, which this client reads and
  does not set.
- **A group's photo** — no command carries a picture for a group; the key is gone
  from the card's footer until one does.

Do not build a screen for any of these, and do not invent a client-side guess for
one: a key that cannot do its job is not advertised.

---

## 13. Where the spec and the frames disagree

Found while writing this brief, listed rather than filled in:

1. **Layout.** §5 describes four panes; every frame from the branch shows two with
   a wallpaper behind them. A builder told to follow §5 would produce a different
   program from the one the frames show.
2. **Ink system.** §4.1–4.2 fix one dark palette and forbid themes; the branch has
   seventeen-colour skins per theme, four wallpaper paints and a per-card `&Skin`.
3. **Search.** §10.6 contradicts itself about the in-conversation mode (see §11
   above).
4. **`Ctrl-J`** is bound twice, to two different things (§8.2 and §8.5).
5. **The status bar and the rail** are described in detail in §5.1 and appear in no
   frame the branch draws.
6. **Frame sizes** are given per screen in §10 as fractions of the terminal with
   minimums and maximums, while the frames in section 9 are fixed cell counts for a
   100-column terminal. The two are compatible only if the card widths (34 for
   contact, 52 for settings, 40 for jump) are read as the minimums.
