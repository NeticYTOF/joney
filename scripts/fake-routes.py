#!/usr/bin/env python3
"""Every route a test asks the fake about must be one the fake records.

`Fake::asked()` compares the route string exactly, and the fake records the pattern it matched - the
row from `ROUTES` - not the path the client sent. So `asked("DELETE /devices")` is not a weak
assertion, it is a failing one: the recorded key is `DELETE /devices/*`, the lookup returns nothing,
and an assertion of `len() == 1` fails with the code correct.

That cost three tests in one night. This reads `ROUTES` out of the fake and every `asked`/`refuses`
literal in the tree, and reports the ones that can never match.

    python3 scripts/fake-routes.py
    python3 scripts/fake-routes.py --selftest
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FAKE = os.path.join(ROOT, 'crates', 'joney-daemon', 'tests', 'bridge.rs')


def route_patterns(text):
    """The rows of `const ROUTES`, which are what the fake records when it answers."""
    start = text.index('const ROUTES')
    body = text[start:]
    end = body.index('];')
    return set(re.findall(r'\("([A-Z]+ [^"]+)"', body[:end]))


def asked_literals(text):
    """`asked("...")` and `refuses("...", ..)` with a literal route, and the line they sit on."""
    out = []
    for m in re.finditer(r'\.(asked|refuses)\(\s*"([^"]*)"', text):
        out.append((text.count('\n', 0, m.start()) + 1, m.group(1), m.group(2)))
    return out


def check(text, patterns):
    bad = []
    for line, call, route in asked_literals(text):
        if route not in patterns:
            bad.append((line, call, route))
    return bad


def _literal_count(root):
    n = 0
    for base, dirs, files in os.walk(os.path.join(root, 'crates')):
        dirs[:] = [d for d in dirs if d != 'target']
        for name in files:
            if not name.endswith('.rs'):
                continue
            body = open(os.path.join(base, name), encoding='utf-8', errors='replace').read()
            n += len(re.findall(r'\.(?:asked|refuses)\(\s*"', body))
    return n


def main():
    text = open(FAKE, encoding='utf-8', errors='replace').read()
    patterns = route_patterns(text)

    if '--selftest' in sys.argv:
        # The proof it can fail, kept beside the check: the two lookups that cost a night, and one
        # that is right.
        cases = [
            ('fake.asked("DELETE /devices")', True, 'a literal path where the fake records a pattern'),
            ('fake.asked("GET /devices/sales/passkey")', True, 'a path with an id in it'),
            ('fake.asked("DELETE /devices/*")', False, 'the pattern itself'),
            ('fake.asked("POST /user/block")', False, 'a route with no wildcard'),
        ]
        fails = 0
        for line, should_flag, why in cases:
            flagged = bool(check(line, patterns))
            ok = flagged == should_flag
            fails += 0 if ok else 1
            print(f'  {"ok  " if ok else "FAIL"}  {"flagged" if flagged else "passed ":8} {why}')
        print('selftest', 'passes' if not fails else f'FAILS ({fails})')
        return 1 if fails else 0

    bad = []
    scanned = 0
    for base, dirs, files in os.walk(os.path.join(ROOT, 'crates')):
        dirs[:] = [d for d in dirs if d != 'target']
        for name in files:
            if not name.endswith('.rs'):
                continue
            path = os.path.join(base, name)
            body = open(path, encoding='utf-8', errors='replace').read()
            if '.asked(' not in body and '.refuses(' not in body:
                continue
            scanned += 1
            for line, call, route in check(body, patterns):
                bad.append((os.path.relpath(path, ROOT), line, call, route))

    total = 0
    dynamic = 0
    for base, dirs, files in os.walk(os.path.join(ROOT, 'crates')):
        dirs[:] = [d for d in dirs if d != 'target']
        for name in files:
            if not name.endswith('.rs'):
                continue
            body = open(os.path.join(base, name), encoding='utf-8', errors='replace').read()
            total += len(re.findall(r'\.(?:asked|refuses)\(', body))
    dynamic = total - _literal_count(ROOT)
    print(f'{len(patterns)} route patterns, {scanned} files with a lookup')
    if dynamic:
        # Not a pass and not a failure: a lookup whose route is built at runtime is outside what a
        # scan can see, and a check that quietly skips it reads exactly like a clean tree.
        print(f'{dynamic} lookup(s) build their route at runtime and are not checked')
    if bad:
        print('lookups that can never match:', len(bad))
        for path, line, call, route in bad:
            print(f'  {path}:{line}: {call}("{route}") - the fake records no such route')
        return 1
    print('every asked/refuses route is one the fake records')
    return 0


if __name__ == '__main__':
    sys.exit(main())
