# The smoke path: one command, against the real bridge

Unit tests run against a fake. The fake is a few hundred lines written from the same documents the
client is, so a mistake in reading a document is a mistake in both and the tests agree with it. Nothing
in this tree can tell the difference between "the fake agrees with us" and "WhatsApp agrees with us".
This can.

    python scripts/smoke.py --socket \\.\pipe\joney
    python scripts/smoke.py --yes                  # also sends one message and cancels one schedule

Start the daemon first, with the phone linked. The script connects to the same socket the interface
uses and drives the real commands in the order a person would.

## What it does

| Step | Command | Passes when |
|---|---|---|
| hello | `hello` | the daemon answers with a protocol version |
| subscribe | `subscribe` | events start arriving |
| account | `account_list` | there is a slot and it is linked |
| chats | `chats_list` | the list has something in it; the run uses the newest chat, or `--chat` |
| read | `load_messages` | a page comes back |
| send | `send_text` | the message is sent **and** comes back as a `MessageNew` event over the socket |
| download | `download_media` | the file lands, and `MediaReady` says where |
| search | `search_in_chat` | a word from the page it just read finds that message |
| schedule | `schedule_send` | a schedule is made, appears in `schedules_list`, and is cancelled |

`--yes` is required for anything that writes: step 6 sends a real message to a real person, and step 9
leaves a real schedule behind if it is not cancelled. Nothing here deletes anything.

## Why each step is the one it is

- **The send waits for the event, not for the reply.** A reply says the daemon accepted it; the event
  says WhatsApp took it and the chat moved. The gap between those two is the whole point of the path.
- **Search uses a word from the page it just read**, so a failure means the index is wrong rather than
  that the query was.
- **The download picks the newest message that has media**, so it does not depend on the chat being
  chosen for it.
- **The schedule is cancelled in the same run.** A smoke test that leaves a message to fire ten
  minutes later is a test that sends something while nobody is looking.

## Step 9 was a trap, and it is fixed

`ScheduleChange { id, action }` carried a field called `id`, and the request envelope carries one
too (`Request { id, #[serde(flatten)] command }`). Serialised, the request had two `id` keys and
serde kept one, so the reply could go out against the wrong id, or the command could name the wrong
schedule, while both sides looked right. Twelve commands had it: `schedule_change`, `label_rename`,
`label_delete` and the nine channel commands. They now say what they name - `schedule_id`,
`label_id`, `channel_id` - and `scripts/proto-fields.py` fails on any `Command` variant with a
field called `id`, so a thirteenth cannot land. Step 9 sends `schedule_id`.


## It has never been run

There is no phone and no bridge on the machine this was written on, so this script is written and
unproven - which is the same state as everything else from the night. What it is for is the first hour
after the build: run it, and every line that says FAIL is a real gap between this client and WhatsApp,
in a place no fake could show.
