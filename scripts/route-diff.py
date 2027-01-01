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

    `POST /user/avatar` and `DELETE /user/avatar` share a path with the GET this side does have, and a
    path-only comparison called both of them covered. The method is read from the nearest call shape
    above the literal: `self.get`, `self.post_*`, `reqwest::Method::X`, `self.send_ok(req...)`.
    """
    out = set()
    if not os.path.exists(CLIENT):
        return out
    lines = open(CLIENT, encoding='utf-8', errors='replace').read().split('\n')
    for i, line in enumerate(lines):
        for m in re.finditer(r'"(/[a-z0-9_\-/{}]*)', line):
            method = None
            for back in range(i, max(-1, i - 8), -1):
                window = lines[back]
                hit = re.search(r'reqwest::Method::(GET|POST|PUT|PATCH|DELETE)', window)
                if hit:
                    method = hit.group(1)
                    break
                # `self` is often on the line above the call, so the shapes are matched without it.
                if re.search(r'\.get\(', window):
                    method = 'GET'
                    break
                if re.search(r'\.(post_ok|post_json|post_json_send)\(', window):
                    method = 'POST'
                    break
            out.add(f'{method or "GET"} {norm(m.group(1))}')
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
    no_fake = sorted(r for r in real if r not in fake)
    print(f'bridge routes: {len(real)}')
    print(f'client calls:  {len(client)}')
    print(f'fake routes:   {len(fake)}')
    print(f'no client method: {len(no_client)}')
    print(f'no fake entry:    {len(no_fake)}')
    if '--missing' in sys.argv:
        for r in no_client:
            print(f'  {r}')
        return
    for r in no_client:
        mark = '' if r not in no_fake else '   (also absent from the fake)'
        print(f'  {r}{mark}')


if __name__ == '__main__':
    main()
