#!/usr/bin/env python3
"""Every Rust file in the tree is brace-balanced, counted properly.

Two of tonight's patch scripts aborted on a crude counter that treats a char literal or a `'{'` inside
a string as a brace. A check that cries wolf gets ignored, which is worse than no check, so this one
skips strings, char literals and comments the way the compiler does.

    python3 scripts/braces.py
    python3 scripts/braces.py --selftest
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def depth_of(src):
    """Final brace depth, and the line the depth first went negative (0 if it never did)."""
    i = 0
    depth = 0
    line = 1
    first_bad = 0
    n = len(src)
    while i < n:
        c = src[i]
        if c == '\n':
            line += 1
            i += 1
            continue
        if src.startswith('//', i):
            j = src.find('\n', i)
            i = n if j < 0 else j
            continue
        if src.startswith('/*', i):
            j = src.find('*/', i + 2)
            line += src.count('\n', i, n if j < 0 else j)
            i = n if j < 0 else j + 2
            continue
        if c == 'r' and src.startswith('r', i) and re.match(r'r#*"', src[i:i + 4]):
            # A raw string: `r"..."` or `r#"..."#`, closed by the same number of hashes. Without this
            # the fake's own schema literals read as a dozen unbalanced braces.
            m = re.match(r'r(#*)"', src[i:i + 8])
            hashes = m.group(1)
            close = '"' + hashes
            j = src.find(close, i + m.end())
            if j < 0:
                j = n - len(close)
            line += src.count('\n', i, j)
            i = j + len(close)
            continue
        if c == '"':
            j = i + 1
            while j < n:
                if src[j] == '\\':
                    j += 2
                    continue
                if src[j] == '"':
                    break
                j += 1
            line += src.count('\n', i, j)
            i = j + 1
            continue
        if c == "'":
            m = re.match(r"'(?:\\.|[^'\\])'", src[i:i + 8])
            if m:
                i += m.end()
                continue
            i += 1
            continue
        if c == '{':
            depth += 1
        elif c == '}':
            depth -= 1
            if depth < 0 and not first_bad:
                first_bad = line
        i += 1
    return depth, first_bad


def main():
    if '--selftest' in sys.argv:
        cases = [
            ('fn f() { let s = "{"; }', 0, 'a brace inside a string'),
            ("fn f() { let c = '{'; }", 0, 'a char literal brace'),
            ('fn f() { // }\n}', 0, 'a brace inside a comment'),
            ('fn f() {', 1, 'a file that is missing a close'),
            ('fn f() {} }', -1, 'a file with one too many'),
        ]
        fails = 0
        for src, want, why in cases:
            got, _ = depth_of(src)
            ok = got == want
            fails += 0 if ok else 1
            print(f'  {"ok  " if ok else "FAIL"}  depth {got:2} (want {want:2})  {why}')
        print('selftest', 'passes' if not fails else f'FAILS ({fails})')
        return 1 if fails else 0

    bad = []
    for base, dirs, files in os.walk(os.path.join(ROOT, 'crates')):
        dirs[:] = [d for d in dirs if d != 'target']
        for name in files:
            if not name.endswith('.rs'):
                continue
            path = os.path.join(base, name)
            src = open(path, encoding='utf-8', errors='replace').read()
            depth, first_bad = depth_of(src)
            if depth != 0 or first_bad:
                bad.append((os.path.relpath(path, ROOT), depth, first_bad))
    if bad:
        for path, depth, first_bad in bad:
            where = f'first extra }} on line {first_bad}' if first_bad else 'unclosed at the end'
            print(f'{path}: depth {depth}, {where}')
        return 1
    print('every .rs file is brace-balanced')
    return 0


if __name__ == '__main__':
    sys.exit(main())
