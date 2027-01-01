#!/usr/bin/env python3
"""Every `Command::X { .. }` written in the tree, checked against the enum's real fields.

A field name that the protocol does not have is a compile error, and a compile error is the first
thing a build window finds. Tonight that mistake cost two commits: `id` where the variant says
`call_id`, and a `String` passed where the variant wants an `Option<String>`. This reads the
declaration and compares, so the next one is caught by a script instead of by rustc at 4am.

It also holds the one name a command field may not have. `Request` carries the command flattened
beside its own id (`pub struct Request { id: u64, #[serde(flatten)] command: Command }`), so a
command field called `id` and the request's own `id` are two keys with one name in one JSON object.
serde writes both and one of them wins, which is a request that names the wrong schedule, channel or
label while looking right on both sides of the wire. Twelve variants had it.

It checks field names only, not types: a wrong type still needs the compiler.
"""
import os, re, sys

repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
proto = os.path.join(repo, 'crates', 'joney-protocol', 'src', 'lib.rs')

def variants(path, enum):
    src = open(path, encoding='utf-8', errors='replace').read()
    m = re.search(rf'pub enum {enum} \{{', src)
    if not m:
        sys.exit(f'no enum {enum} in {path}')
    i = m.end(); depth = 1
    start = i
    while i < len(src) and depth:
        if src[i] == '{': depth += 1
        elif src[i] == '}': depth -= 1
        i += 1
    body = src[start:i-1]
    out = {}
    # strip comments so a commented-out field does not count
    body = strip_comments(body)
    pos = 0
    for m in re.finditer(r'(?m)^    ([A-Z]\w*)\s*(\{|\()?', body):
        name = m.group(1); kind = m.group(2)
        if kind == '{':
            j = m.end(); d = 1
            while j < len(body) and d:
                if body[j] == '{': d += 1
                elif body[j] == '}': d -= 1
                j += 1
            fields = fields_of(body[m.end():j-1])
            out[name] = ('struct', fields)
        elif kind == '(':
            j = body.index(')', m.end())
            out[name] = ('tuple', None)
        else:
            out[name] = ('unit', None)
    return out

def strip_comments(s):
    # A `//` inside a string is not a comment: `s("https://example.com/a")` lost its tail that way,
    # and the field after it read as missing.
    return re.sub(r'"(?:\\.|[^"\\])*"|//[^\n]*',
                  lambda m: '' if m.group(0).startswith('//') else m.group(0), s)

def fields_of(span):
    """The field names of a struct literal or a struct-variant body.

    Split on the commas that belong to the literal, then take the word before the first `:` of each
    segment. A regex over the whole span read `assertion: serde_json::Value` as two fields, because
    the `::` in the type looked like a separator: the type's own colons are not field separators.
    """
    # A field can carry an attribute and a doc comment above it: `#[serde(default)]` in front of
    # `voice_note: bool` made the segment start with `#` and the field disappeared, which read as a
    # literal naming a field the protocol does not have. Strip both before splitting.
    span = re.sub(r'#\[[^\]]*\]', '', span)
    span = re.sub(r'(?m)^\s*//[/!]?[^\n]*$', '', span)
    segs, depth, cur = [], 0, ''
    for ch in span:
        if ch in '([{<':
            depth += 1
        elif ch in ')]}>':
            depth -= 1
        if ch == ',' and depth == 0:
            segs.append(cur)
            cur = ''
        else:
            cur += ch
    segs.append(cur)
    out = set()
    for seg in segs:
        m = re.match(r'^\s*(\w+)\s*:', seg)
        if m:
            out.add(m.group(1))
    return out


V = variants(proto, 'Command')

RESERVED = {'id'}

def id_collisions(table):
    """Variants declaring a field the flattened `Request` already owns."""
    return sorted(n for n, (kind, fields) in table.items() if kind == 'struct' and fields & RESERVED)

def literals(path):
    src = open(path, encoding='utf-8', errors='replace').read()
    lines = src.split('\n')
    for hit in re.finditer(r'Command::(\w+)\s*\{', src):
        name = hit.group(1)
        j = hit.end(); d = 1
        while j < len(src) and d:
            c = src[j]
            if c == '"':
                j += 1
                while j < len(src) and src[j] != '"':
                    j += 2 if src[j] == '\\' else 1
            elif c == '{': d += 1
            elif c == '}': d -= 1
            j += 1
        inner = src[hit.end():j-1]
        inner = strip_comments(inner)
        got = set()
        # Split the literal on the commas that are its own, then read each field. A segment is
        # `name: value` or the shorthand `name`; anything else (a `..base`, a nested brace) is
        # skipped rather than guessed at. Matching identifiers by regex alone counted the value
        # of `id: channel` as a field called `channel`.
        segs, depth, cur = [], 0, ''
        for ch in inner:
            if ch in '([{': depth += 1
            elif ch in ')]}': depth -= 1
            if ch == ',' and depth == 0:
                segs.append(cur); cur = ''
            else:
                cur += ch
        segs.append(cur)
        # A match arm destructures with `..` or `_`: it names the fields it uses, not all of them,
        # so comparing it with the declaration says nothing.
        if any(s.strip() in ('..', '_') or s.strip().startswith('..') for s in segs):
            continue
        for seg in segs:
            seg = seg.strip()
            m = re.match(r'^(\w+)\s*:(?!:)', seg)
            if m: got.add(m.group(1)); continue
            m = re.match(r'^(\w+)$', seg)
            if m and m.group(1) not in ('ref', 'mut'): got.add(m.group(1))
        line = src.count('\n', 0, hit.start()) + 1
        yield line, name, got

if '--selftest' in sys.argv:
    # The proof that this check can fail, kept next to the check. A gate that has never been shown
    # to fail is worth less than nothing: it reads as coverage.
    cases = [
        ('Command::CallAnswer { id: s("x") }', True, 'call_id, written as id'),
        ('Command::CommunityInfo { jid: s("1") }', False, 'the right field'),
        ('Command::SendLink { chat_jid: s("a"), url: s("https://e.com/a"), caption: s("c") }',
         False, 'a // inside a string is not a comment'),
        ('Command::ChatGet { chat_jid: s("a"), ..base }', False, 'a spread is not a missing field'),
    ]
    fails = 0
    # The reserved-name rule, shown to fail on a variant that carries `id` and to pass without one.
    for fake, should_flag, why in [
        ({'Fake': ('struct', {'id', 'action'})}, True, 'a command field named id collides with Request::id'),
        ({'Fake': ('struct', {'schedule_id', 'action'})}, False, 'a named target does not collide'),
        ({'Fake': ('unit', None)}, False, 'a unit variant has no fields'),
    ]:
        flagged = bool(id_collisions(fake))
        ok = flagged == should_flag
        fails += 0 if ok else 1
        print(f'  {"ok  " if ok else "FAIL"}  {"flagged" if flagged else "passed ":8} {why}')
    for lit, should_flag, why in cases:
        name = re.match(r'Command::(\w+)', lit).group(1)
        kind, fields = V[name]
        segs = [s.strip() for s in lit[lit.index('{')+1:lit.rindex('}')].split(',')]
        if any(s == '..' or s.startswith('..') for s in segs):
            got = None
        else:
            got = set()
            for s in segs:
                m = re.match(r'^(\w+)\s*:(?!:)', s)
                if m: got.add(m.group(1))
                elif re.match(r'^\w+$', s): got.add(s)
        flagged = got is not None and got != fields
        ok = flagged == should_flag
        fails += 0 if ok else 1
        print(f'  {"ok  " if ok else "FAIL"}  {"flagged" if flagged else "passed ":8} {why}')
    print('selftest', 'passes' if not fails else f'FAILS ({fails})')
    sys.exit(1 if fails else 0)

bad = 0; checked = 0
for root, dirs, files in os.walk(os.path.join(repo, 'crates')):
    dirs[:] = [d for d in dirs if d not in ('target', '.git')]
    for f in files:
        if not f.endswith('.rs'): continue
        path = os.path.join(root, f)
        for line, name, got in literals(path):
            if name not in V:
                print(f'{os.path.relpath(path, repo)}:{line}: Command::{name} is not a variant'); bad += 1; continue
            kind, fields = V[name]
            checked += 1
            if kind != 'struct':
                print(f'{os.path.relpath(path, repo)}:{line}: Command::{name} is {kind} but written with fields'); bad += 1
            elif got != fields:
                missing = fields - got; extra = got - fields
                msg = []
                if missing: msg.append('missing ' + ','.join(sorted(missing)))
                if extra: msg.append('not a field: ' + ','.join(sorted(extra)))
                print(f'{os.path.relpath(path, repo)}:{line}: Command::{name}: ' + '; '.join(msg)); bad += 1
collide = id_collisions(V)
for n in collide:
    print(f'crates/joney-protocol/src/lib.rs: Command::{n} has a field named `id`; '
          f'the flattened Request already owns that key. Name the target: channel_id, label_id, schedule_id')
    bad += 1
print(f'{checked} literals checked, {len(V)} variants scanned, {bad} wrong')
sys.exit(1 if bad else 0)
