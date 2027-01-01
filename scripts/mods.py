#!/usr/bin/env python3
"""Every `.rs` file under a crate's `src/` is declared by a `mod` somewhere.

A file nobody declares is not compiled: its functions are dead, its tests are never collected, and the
counts in every document that says how many tests there are go quietly wrong. One of those was found
in another tree with eleven tests in it.

Rust's rules, which this follows: `src/lib.rs` and `src/main.rs` are roots, `src/bin/*.rs` are roots
of their own crates, `src/foo.rs` is declared by `mod foo;` in its parent module, and `src/foo/mod.rs`
is the parent module itself.

    python3 scripts/mods.py
    python3 scripts/mods.py --selftest
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def declares(text, name):
    """Whether this module declares `name`: `mod name;`, `pub mod name;`, `#[path] mod name;`."""
    return re.search(rf'(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+{re.escape(name)}\s*;', text) is not None


def cargo_roots(crate_dir):
    """The files a Cargo.toml names as a target: `[[bin]] path = "src/fake.rs"` is a root.

    Without this, a crate whose binaries live beside its lib - `joney-sidecar`'s fake sidecar and its
    probe - looks like two files nobody declares. They are compiled; they are just their own crates.
    """
    manifest = os.path.join(crate_dir, 'Cargo.toml')
    if not os.path.exists(manifest):
        return set()
    text = open(manifest, encoding='utf-8', errors='replace').read()
    roots = set()
    for m in re.finditer(r'(?m)^\s*path\s*=\s*"([^"]+)"', text):
        roots.add(m.group(1).replace('\\', '/'))
    return roots


def check(files, roots=()):
    """`files`: every `.rs` under one crate's src.

    The texts are keyed by the path relative to `src/`, which is what the parent lookup uses: keying
    them by the full path made every module look undeclared, which is the failure mode this whole
    script exists to catch, one level up.
    """
    texts = {}
    for f in files:
        rel = f.replace('\\', '/').split('/src/', 1)[-1]
        with open(f, encoding='utf-8', errors='replace') as fh:
            texts[rel] = fh.read()
    missing = []
    for f in files:
        rel = f.replace('\\', '/').split('/src/', 1)[-1]
        if rel in ('lib.rs', 'main.rs') or rel.startswith('bin/') or f'src/{rel}' in roots:
            continue  # a root, a crate of its own, or a target Cargo.toml names
        parts = rel.split('/')
        if parts[-1] == 'mod.rs':
            name = parts[-2]
            parent = '/'.join(parts[:-2])
        else:
            name = parts[-1][:-3]
            parent = '/'.join(parts[:-1])
        candidates = []
        for p in ([parent] if parent else []):
            candidates += [f'{p}/mod.rs', f'{p}.rs']
        if not candidates:
            candidates = ['lib.rs', 'main.rs']
        declared = any(declares(texts.get(c, ''), name) for c in candidates)
        if not declared:
            missing.append((rel, name, candidates))
    return missing


def main():
    if '--selftest' in sys.argv:
        # The proof it can fail, kept beside the check. `declares` is the whole rule, so it is what
        # the cases exercise; a case that expected the opposite of what the rule says would fail here
        # rather than on a tree with an undeclared file in it.
        cases = [
            ('pub mod store;', 'store', True, 'a plain declaration'),
            ('pub(crate) mod store;', 'store', True, 'a restricted one'),
            ('// mod store;', 'store', False, 'a commented-out declaration'),
            ('mod cache;', 'store', False, 'a declaration of something else'),
            ('pub mod store { }', 'store', False, 'an inline module is not a file'),
        ]
        fails = 0
        for text, name, want, why in cases:
            got = declares(text, name)
            ok = got == want
            fails += 0 if ok else 1
            print(f'  {"ok  " if ok else "FAIL"}  {"declared" if got else "absent  ":9} {why}: {text}')
        print('selftest', 'passes' if not fails else f'FAILS ({fails})')
        return 1 if fails else 0

    bad = []
    crates = 0
    for crate in sorted(os.listdir(os.path.join(ROOT, 'crates'))):
        src = os.path.join(ROOT, 'crates', crate, 'src')
        if not os.path.isdir(src):
            continue
        crates += 1
        files = []
        for base, dirs, names in os.walk(src):
            dirs[:] = [d for d in dirs if d != 'target']
            for n in names:
                if n.endswith('.rs'):
                    files.append(os.path.join(base, n))
        for rel, name, candidates in check(files, cargo_roots(os.path.join(ROOT, 'crates', crate))):
            bad.append((crate, rel, name, candidates))
    print(f'{crates} crates scanned')
    if bad:
        print('files nothing declares:', len(bad))
        for crate, rel, name, candidates in bad:
            print(f'  {crate}/src/{rel}: no `mod {name};` in {", ".join(candidates)}')
        return 1
    print('every .rs under src is declared')
    return 0


if __name__ == '__main__':
    sys.exit(main())
