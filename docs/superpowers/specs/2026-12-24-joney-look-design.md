# joney's look

24 December 2026. This replaces the look, layout and keys in `docs/ui-spec.md`
(sections 4 to 8, and the regions drawn in 10.4, 10.5 and 10.7). What that file
says about WhatsApp's limits (section 3) and the memory budget (section 9) still
stands.

## Why

joney is for using WhatsApp every day from a terminal. Two things matter: that
anybody who has used WhatsApp Web can use it without reading anything, and that
it is lovely to look at. It fails if it needs a cheat sheet, or if it is pretty
and heavy.

## What was asked for

- Every theme janem has, koi above all, as well as joney's own.
- janem's themes exactly as they are in janem, movement and all.
- Bubbles the wallpaper shows through.
- One cursed theme: a dolphin balancing a mango, and netic on the horizon.
- Extremely easy to understand, the way WhatsApp Web is.
- The builder's own creative direction, over the old UI spec.

## Approaches

1. **WhatsApp Web's shape with living wallpapers (taken).** Chats on the left,
   the conversation on the right, bubbles on both sides. The scene is the chat
   wallpaper. Familiar at once, and the scenery has a reason to be there.
2. **janem's layout with WhatsApp's data.** Less work, but it is built round
   servers and channels, and it is driven by single letter keys.
3. **The old spec with colours swapped.** Cheapest, and it would look it.

## The layout

- **Chats:** title, search box, `All / Unread / Groups` chips, then two-line rows
  with a coloured avatar, the name, the time, the last message and an unread
  badge.
- **Conversation:** who it is and what they are doing at the top, then bubbles.
  Theirs are on the left, yours are on the right with time and ticks inside.
- **Message box:** always there, with buttons for a file, an emoji and send.
- **Bottom line:** three or four keys that work right now, in words.
- Under 80 columns it is one pane at a time.

## Using it

- Typing writes to the open chat. Typing in the chat list searches it.
- Arrows move, `Enter` opens or sends, `Esc` goes back. No letter is a command.
- Everything can be clicked, the wheel scrolls, and rows light under the pointer.
- `Up` from an empty box walks the messages. `Enter` on one opens its menu:
  reply, react, copy, edit, forward, star, delete.
- `F1` is help, `F2` is the next theme, `F3` is the list of themes.
- Anything that deletes asks first, and says what will happen.

## Themes

Twenty-one. Thirteen are shared with janem: creme, marble, porcelain, sakura,
matcha, dusk, koi, tide, rain, aurora, lagoon, kintsugi and mango (a dolphin, a
mango, and netic in the sunset). Eight are joney's: ember, doodle, indigo,
firefly, chai, jali, kites, marigold. **koi is the default.**

The shared ones use janem's own scenery code, in `scenery/`. joney's first plan was
to write its own versions; they never looked as good, so the real ones were brought
over. joney's eight are painted by `wallpaper/`.

A theme is written as a paper, an ink, an accent, a colour for your own bubbles
and four colours to paint with. Every other colour is worked out from those and
moved until it can be read. The choice is kept in `ui.json` beside joney's config.

## Glass

The scene is painted over the whole window, and everything else lies on it as
tinted glass: 70% of its own colour for a bubble, 84% for the chat list and the
bars. Behind a letter the scene is one flat colour, and the ink is moved if it
would be under 4.5 to 1 on it. Popups, fields, avatars and the linking code are solid.

## Motion, and resting

Popups open, sent messages run a light along the box, one theme melts into the
next. No key waits for any of it. The scene moves at sixty frames a second for as
long as the window has the focus, faster for a moment when a message lands, and
stops at once when it loses it. Motion can be turned off in the menu.

Measured on 24 December 2026, 120x36, koi, in a real pseudo terminal: 60 frames a
second for 25 to 32% of one core, 13 MB. Out of focus: no frames and no CPU. So the
1% idle budget in the old spec holds for a window in the background or with motion
off, and not for one being looked at. `examples/speed.rs` measures every theme.

## Calls made by the builder

- Reactions, search inside a chat, pinning, muting and archiving use the
  daemon's commands as they are. Calls, channels and statuses the daemon answers
  as unsupported are not given buttons.
- Pictures are half blocks, decoded off the drawing thread at the size shown.
- The UI still links no database, no network client and no TLS.

## Not in this piece of work

Voice recording, polls being made, group admin, settings screens. They take this
look when they are built.
