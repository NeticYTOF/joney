#!/usr/bin/env python3
"""What the bridge serves that this side cannot ask for.

Reads the bridge's route table, the client's request paths and the fake's route table, and prints the
difference. The list it prints is the roadmap: a route with no client method is a capability the
bridge has and this side has never used.

    python3 scripts/route-diff.py            # the whole picture
    python3 scripts/route-diff.py --missing  # only the routes with no client method
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GO = os.path.join(ROOT, '.bridge', 'src', 'src')
CLIENT = os.path.join(ROOT, 'crates', 'joney-bridge', 'src', 'client.rs')
FAKE = os.path.join(ROOT, 'crates', 'joney-daemon', 'tests', 'bridge.rs')


def norm(path):
    return re.sub(r'[:{}][A-Za-z_]*\}?', '*', path)


def go_routes():
    out = set()
    for root, _, files in os.walk(os.path.join(GO, 'ui', 'rest')):
        for name in files:
            if not name.endswith('.go') or name.endswith('_test.go'):
                continue
            with open(os.path.join(root, name), encoding='utf-8', errors='replace') as fh:
                for line in fh:
                    m = re.search(r'app\.(Get|Post|Put|Delete|Patch)\("([^"]+)"', line)
                    if m:
                        out.add(f'{m.group(1).upper()} {norm(m.group(2))}')
    return out


def client_paths():
    """Paths the client asks for, with the method, because a path is not a route.

    Read per function, not per line. A literal's method can sit above it, below it, or in a
    `reqwest::Method` a few lines away, and a line-distance guess got `device_delete` wrong: it builds
    the url first and calls `.delete(url)` under it, which read as a GET and put a route the fake
    answers on the missing list. So each function contributes every method it uses against every path
    it mentions.

    That over-approximates, and the direction matters: a wrong method only ever makes a route look
    covered, so this can hide a gap and cannot invent one. An invented gap is the expensive mistake -
    the next person spends a window chasing a route that was never missing.
    """
    out = set()
    if not os.path.exists(CLIENT):
        return out
    text = open(CLIENT, encoding='utf-8', errors='replace').read()
    # split on the function signature lines, keeping each body with its name
    starts = [m.start() for m in re.finditer(r'(?m)^    pub (?:async )?fn ', text)]
    starts.append(len(text))
    for a, b in zip(starts, starts[1:]):
        body = text[a:b]
        methods = set()
        for m in re.finditer(r'reqwest::Method::(GET|POST|PUT|PATCH|DELETE)', body):
            methods.add(m.group(1))
        for shape, name in [
            (r'\.get\(', 'GET'), (r'\.(post_ok|post_json|post_json_send)\(', 'POST'),
            (r'\.delete\(', 'DELETE'), (r'\.put\(', 'PUT'), (r'\.patch\(', 'PATCH'),
        ]:
            if re.search(shape, body):
                methods.add(name)
        paths = {norm(m.group(1)) for m in re.finditer(r'"(/[a-z0-9_\-/{}]*)', body)}
        if not paths:
            continue
        for method in (methods or {'GET'}):
            for path in paths:
                out.add(f'{method} {path}')
    return out


def fake_routes():
    out = set()
    if not os.path.exists(FAKE):
        return out
    with open(FAKE, encoding='utf-8', errors='replace') as fh:
        for line in fh:
            m = re.match(r'\s+\("([A-Z]+ [^"]+)",', line)
            if m:
                out.add(m.group(1))
    return out


def called_literally(route, client):
    """Whether the client asks for this route by its own path.

    `covered` lets a wildcard on either side match, which is right for "can this side ask for it" and
    wrong for "does this side ask for it": `send_media` builds `/send/{field}`, so its wildcard covered
    `POST /send/interactive`, a route nothing calls, and put it on the fake's missing list.
    """
    want_method, want_path = route.split(' ', 1)
    want = want_path.strip('/').split('/')
    for have in client:
        have_method, have_path = have.split(' ', 1)
        if have_method != want_method:
            continue
        got = have_path.strip('/').split('/')
        if len(got) != len(want):
            continue
        if all(w == '*' or g == w for g, w in zip(got, want)):
            return True
    return False


def covered(route, client):
    """A route is covered when a client path matches it segment by segment, `*` on either side
    matching anything. `send_media` builds `format!("/send/{field}")`, so the client's own wildcard
    covers five bridge routes and a literal comparison would call them missing."""
    want_method, want_path = route.split(' ', 1)
    want = want_path.strip('/').split('/')
    for have in client:
        have_method, have_path = have.split(' ', 1)
        # A path is not a route: `POST /user/avatar` and `GET /user/avatar` are different questions, and
        # comparing paths alone called the write covered by the read.
        if have_method != want_method:
            continue
        have = have_path
        got = have.strip('/').split('/')
        if len(got) != len(want):
            continue
        if all(g == '*' or w == '*' or g == w for g, w in zip(got, want)):
            return True
    return False


# Paths the client builds in a variable and sends through one call. A static scan cannot see the
# method beside the literal, so they are named here rather than silently counted as missing: each one
# is a `match` on an action in `group_update_participants` or `group_request`.
BUILT_IN_VARIABLES = {
    'POST /group/participants',
    'POST /group/participants/remove',
    'POST /group/participants/promote',
    'POST /group/participants/demote',
    'POST /group/participant-requests/approve',
    'POST /group/participant-requests/reject',
}


def main():
    real, client, fake = go_routes(), client_paths(), fake_routes()
    no_client = sorted(
        r for r in real if r not in BUILT_IN_VARIABLES and not covered(norm(r), client)
    )
    # Only a route the client actually calls can be a gap in the fake: the fake exists to answer the
    # client, so a route neither side uses cannot be answered wrongly. Counting all of them printed a
    # number nobody could act on, and a bare count reads as a finding - the first time I quoted this
    # list I said the fake was missing `DELETE /devices/*`, which it has had all along.
    no_fake = sorted(
        r for r in real
        if r not in BUILT_IN_VARIABLES and called_literally(norm(r), client) and r not in fake
    )
    print(f'bridge routes: {len(real)}')
    print(f'client calls:  {len(client)}')
    print(f'fake routes:   {len(fake)}')
    print(f'no client method: {len(no_client)}')
    print(f'no fake entry:    {len(no_fake)}   (routes the client calls that the fake cannot answer)')
    for r in no_fake:
        print(f'  {r}')
    if '--missing' in sys.argv:
        for r in no_client:
            print(f'  {r}')
        return
    for r in no_client:
        print(f'  {r}')


if __name__ == '__main__':
    main()
