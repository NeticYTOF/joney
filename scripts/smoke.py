#!/usr/bin/env python3
"""The end-to-end path, against the real bridge. One command, and it prints what passed.

Unit tests run against a fake. They prove the shapes and they prove nothing about WhatsApp: the fake
is a few hundred lines written from the same document as the client, so a mistake in reading the
document is a mistake in both. This is the other side of that - a script that drives a running daemon
through the same socket the interface uses, against a real phone and a real account.

    python scripts/smoke.py                    # connect, and report what it can do without writing
    python scripts/smoke.py --yes              # also send one message and cancel one schedule
    python scripts/smoke.py --chat 91...@s.whatsapp.net --yes
    python scripts/smoke.py --socket /run/user/1000/joney.sock --yes

What it does, in order, printing one line per step:

  1. hello        the handshake, and the protocol version both sides speak
  2. subscribe    start receiving events before anything is asked for
  3. account      the device slot, and whether the phone is linked
  4. chats        the chat list, and which chat this run will use
  5. read         one page of messages from that chat
  6. send         one message, then wait for it to come back as an event - only with --yes
  7. download     the file behind the newest message that has one, if any
  8. search       a word from the page it just read, and the hits it finds
  9. schedule     a send ten minutes out, listed, then cancelled - only with --yes

`--yes` is required for anything that writes to WhatsApp, because step 6 sends a real message to a
real person and step 9 leaves a real schedule behind if it is not cancelled. Nothing here deletes
anything.

It has never been run against a real bridge. That is what it is for: it is the only thing in this
tree that can tell the difference between "the fake agrees with us" and "WhatsApp agrees with us".
"""
import argparse
import json
import os
import queue
import socket
import sys
import threading
import time

DEFAULT_PIPE = r'\\.\pipe\joney'


class Wire:
    """A line of JSON each way, over a named pipe or a unix socket."""

    def __init__(self, path):
        self.path = path
        self.lines = queue.Queue()
        # Events that arrive while a reply is being waited for. Without this an event that lands
        # between the request and its answer is dropped, which is exactly the echo the send step is
        # looking for - and the failure would read as "the message never came back".
        self.seen = []
        self.closed = False
        if os.name == 'nt' or path.startswith('\\\\.\\pipe'):
            self.conn = open(path, 'r+b', buffering=0)
        else:
            self.conn = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            self.conn.connect(path)
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()
        self.next_id = 0

    def _read(self):
        buf = b''
        try:
            while True:
                if hasattr(self.conn, 'recv'):
                    chunk = self.conn.recv(65536)
                else:
                    chunk = self.conn.read(65536)
                if not chunk:
                    break
                buf += chunk
                while b'\n' in buf:
                    line, buf = buf.split(b'\n', 1)
                    line = line.strip()
                    if line:
                        self.lines.put(json.loads(line.decode('utf-8', 'replace')))
        except Exception:
            pass
        self.closed = True

    def write(self, obj):
        data = (json.dumps(obj) + '\n').encode('utf-8')
        if hasattr(self.conn, 'sendall'):
            self.conn.sendall(data)
        else:
            self.conn.write(data)

    def ask(self, command, timeout=90):
        """Send one command and wait for its reply. The reply id is the request id."""
        self.next_id += 1
        request_id = f'smoke-{self.next_id}'
        body = {'id': request_id}
        body.update(command)
        self.write(body)
        deadline = time.time() + timeout
        stray = []
        while time.time() < deadline:
            try:
                msg = self.lines.get(timeout=deadline - time.time())
            except queue.Empty:
                break
            if msg.get('id') == request_id:
                return msg
            if 'ok' in msg or 'code' in msg:
                stray.append(msg)
            self.seen.append(msg)
        hint = ''
        if stray:
            hint = (f'; a reply came back against id {stray[0].get("id")!r} instead, which is what a '
                    f'command field named id does to the envelope id')
        raise TimeoutError(f'no reply to {command.get("cmd")} in {timeout}s{hint}')

    def wait_event(self, name, predicate=None, timeout=60):
        # What arrived while an earlier reply was being read counts too.
        for i, msg in enumerate(self.seen):
            if msg.get('event') == name and (predicate is None or predicate(msg)):
                return self.seen.pop(i)
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                msg = self.lines.get(timeout=deadline - time.time())
            except queue.Empty:
                break
            if msg.get('event') == name and (predicate is None or predicate(msg)):
                return msg
        return None


class Run:
    def __init__(self):
        self.passed = 0
        self.failed = 0
        self.skipped = 0

    def ok(self, step, detail):
        self.passed += 1
        print(f'  PASS  {step:10} {detail}')

    def bad(self, step, detail):
        self.failed += 1
        print(f'  FAIL  {step:10} {detail}')

    def skip(self, step, detail):
        self.skipped += 1
        print(f'  skip  {step:10} {detail}')

    def summary(self):
        print(f'\n{self.passed} passed, {self.failed} failed, {self.skipped} skipped')
        return 1 if self.failed else 0


def main():
    ap = argparse.ArgumentParser(description='Drive a running daemon end to end, against the real bridge.')
    ap.add_argument('--socket', default=DEFAULT_PIPE, help='the daemon socket (default: the Windows named pipe)')
    ap.add_argument('--chat', help='the chat to use; default is the newest in the chat list')
    ap.add_argument('--yes', action='store_true', help='allow the steps that write to WhatsApp')
    ap.add_argument('--keep-schedule', action='store_true', help='leave the scheduled send in place instead of cancelling it')
    ap.add_argument('--timeout', type=int, default=90, help='seconds to wait for one reply')
    args = ap.parse_args()

    run = Run()
    try:
        wire = Wire(args.socket)
    except Exception as err:
        print(f'could not open the daemon socket at {args.socket}: {err}')
        print('start the daemon first, or pass --socket with where it is listening')
        return 2

    # 1. the handshake
    try:
        reply = wire.ask({'cmd': 'hello', 'protocol': 1}, timeout=args.timeout)
        if reply.get('ok'):
            run.ok('hello', f"protocol {json.dumps(reply.get('result'))[:120]}")
        else:
            run.bad('hello', json.dumps(reply.get('error'))[:200])
    except TimeoutError as err:
        run.bad('hello', str(err))
        return run.summary()

    # 2. events, before anything is asked for
    try:
        reply = wire.ask({'cmd': 'subscribe'}, timeout=args.timeout)
        run.ok('subscribe', 'listening for events') if reply.get('ok') else run.bad('subscribe', json.dumps(reply.get('error'))[:200])
    except TimeoutError as err:
        run.bad('subscribe', str(err))

    # 3. the slot and the phone
    chat = args.chat
    try:
        reply = wire.ask({'cmd': 'account_list'}, timeout=args.timeout)
        slots = reply.get('result') or []
        if not reply.get('ok'):
            run.bad('account', json.dumps(reply.get('error'))[:200])
        elif not slots:
            run.bad('account', 'no device slot: this bridge has never been paired. Pair it from the interface first.')
            return run.summary()
        else:
            linked = [s for s in slots if s.get('state') == 'logged_in' or s.get('jid')]
            if linked:
                run.ok('account', f"{len(slots)} slot(s), linked: {linked[0].get('jid') or linked[0].get('phone_number')}")
            else:
                run.bad('account', f"{len(slots)} slot(s), none linked: pair the phone first")
                return run.summary()
    except TimeoutError as err:
        run.bad('account', str(err))
        return run.summary()

    # 4. the chat list
    try:
        reply = wire.ask({'cmd': 'chats_list', 'archived': False}, timeout=args.timeout)
        chats = reply.get('result') or []
        if not reply.get('ok') or not chats:
            run.bad('chats', json.dumps(reply.get('error') or 'empty chat list')[:200])
            return run.summary()
        chat = chat or chats[0].get('jid')
        run.ok('chats', f'{len(chats)} chats, using {chat} ({chats[0].get("name") or "no name"})')
    except TimeoutError as err:
        run.bad('chats', str(err))
        return run.summary()

    # 5. one page
    page = []
    try:
        reply = wire.ask({'cmd': 'load_messages', 'chat_jid': chat, 'before': None, 'limit': 20}, timeout=args.timeout)
        if not reply.get('ok'):
            run.bad('read', json.dumps(reply.get('error'))[:200])
        else:
            page = (reply.get('result') or {}).get('messages') or reply.get('result') or []
            run.ok('read', f'{len(page)} messages, newest {page[0].get("ts") if page else "none"}')
    except TimeoutError as err:
        run.bad('read', str(err))

    # 6. send one, and wait for it to come back
    if not args.yes:
        run.skip('send', 'needs --yes: this sends a real message')
    else:
        text = f'joney smoke {time.strftime("%Y-%m-%d %H:%M:%S")}'
        client_id = f'smoke-{int(time.time())}'
        try:
            reply = wire.ask({'cmd': 'send_text', 'chat_jid': chat, 'text': text,
                              'reply_to': None, 'mentions': [], 'client_id': client_id}, timeout=args.timeout)
            if not reply.get('ok'):
                run.bad('send', json.dumps(reply.get('error'))[:200])
            else:
                echo = wire.wait_event('MessageNew', lambda e: (e.get('message') or {}).get('from_me')
                                       and (e.get('message') or {}).get('text') == text, timeout=args.timeout)
                if echo:
                    run.ok('send', f'sent and came back as MessageNew id={(echo.get("message") or {}).get("id")}')
                else:
                    run.bad('send', 'sent, but no MessageNew came back over the socket in time')
        except TimeoutError as err:
            run.bad('send', str(err))

    # 7. the file behind the newest message that has one
    with_media = next((m for m in page if m.get('media')), None)
    if not with_media:
        run.skip('download', 'no message in this page has media')
    else:
        try:
            reply = wire.ask({'cmd': 'download_media', 'chat_jid': chat,
                              'message_id': with_media.get('id'), 'want': 'full'}, timeout=args.timeout)
            ready = wire.wait_event('MediaReady', lambda e: e.get('message_id') == with_media.get('id'), timeout=args.timeout)
            if reply.get('ok') and ready:
                run.ok('download', f'{ready.get("media", {}).get("bytes")} bytes at {ready.get("media", {}).get("local_path")}')
            else:
                run.bad('download', json.dumps(reply.get('error') or 'no MediaReady')[:200])
        except TimeoutError as err:
            run.bad('download', str(err))

    # 8. search for a word from what was just read
    words = []
    for m in page:
        for w in (m.get('text') or '').split():
            if len(w) > 4 and w.isalpha():
                words.append(w)
                break
        if words:
            break
    if not words:
        run.skip('search', 'nothing on this page to search for')
    else:
        try:
            reply = wire.ask({'cmd': 'search_in_chat', 'chat_jid': chat, 'query': words[0], 'limit': 20}, timeout=args.timeout)
            hits = reply.get('result') or []
            if reply.get('ok') and hits:
                run.ok('search', f'{len(hits)} hits for {words[0]!r}')
            elif reply.get('ok'):
                run.bad('search', f'no hits for {words[0]!r}, a word from a message on this page')
            else:
                run.bad('search', json.dumps(reply.get('error'))[:200])
        except TimeoutError as err:
            run.bad('search', str(err))

    # 9. a schedule, listed and then cancelled
    if not args.yes:
        run.skip('schedule', 'needs --yes: this creates a real schedule')
    else:
        at = int(time.time() * 1000) + 10 * 60 * 1000
        text = f'joney smoke schedule {time.strftime("%H:%M:%S")}'
        try:
            reply = wire.ask({'cmd': 'schedule_send', 'chat_jid': chat, 'text': text,
                              'at': at, 'timezone': 'Asia/Kolkata'}, timeout=args.timeout)
            made = reply.get('result') or {}
            schedule_id = made.get('schedule_id') or made.get('id')
            if not reply.get('ok') or not schedule_id:
                run.bad('schedule', json.dumps(reply.get('error') or made)[:200])
            else:
                listed = wire.ask({'cmd': 'schedules_list', 'status': None}, timeout=args.timeout).get('result') or []
                found = any((s.get('id') == schedule_id) for s in listed)
                run.ok('schedule', f'made {schedule_id}, {"listed" if found else "NOT in the list"}')
                if args.keep_schedule:
                    run.skip('cancel', f'left in place: {schedule_id} at {at}')
                else:
                    # The command carries a field called `id`, and the request envelope carries one
                    # too. If this fails, that collision is why - see the note in docs/smoke.md.
                    cancelled = wire.ask({'cmd': 'schedule_change', 'schedule_id': schedule_id, 'action': 'cancel'}, timeout=args.timeout)
                    if cancelled.get('ok'):
                        run.ok('cancel', f'{schedule_id} cancelled')
                    else:
                        run.bad('cancel', f'{schedule_id} was NOT cancelled: {json.dumps(cancelled.get("error"))[:160]}')
        except TimeoutError as err:
            run.bad('schedule', str(err))

    return run.summary()


if __name__ == '__main__':
    sys.exit(main())
