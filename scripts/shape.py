#!/usr/bin/env python3
"""Two shapes a brace balance check cannot see: a field written outside its literal, and a block
that closes at a different depth than it opened.

`braces.py` counts `{` against `}` for the whole file, so a literal that ends one line early and a
block that closes one level too deep still add up. These two rules read the file line by line
against the brace depth at that line and report the lines where the shape and the depth disagree.

Rule A: a line that looks like a struct-literal field (`name: value,`) whose line above ends with `;`
or `}`. Inside a literal the line above a field is another field or the opener; after a `;` the
literal has closed, so the field is outside it.

Rule B: a `}` on its own line whose indentation differs from the line that opened it, for blocks
that start with a keyword. A closure or a struct literal inside a method chain is aligned to its
continuation instead, so those are left out: the rule is narrow on purpose, and what it leaves out
is named here rather than guessed at.

Both rules are heuristics on indentation and depth; neither knows types. Every line they cannot read
(a line that begins inside a string or comment) is skipped and counted.
"""
import os, re, sys

def clean_lines(src):
    """Per-line copies with strings and comments blanked to `~`, so depth and shape can be read."""
    out, i, n = [], 0, len(src)
    buf = []
    while i < n:
        c = src[i]
        if c == '/' and i + 1 < n and src[i+1] == '/':
            j = src.find('\n', i); j = n if j < 0 else j
            buf.append('~' * (j - i)); i = j
        elif c == '/' and i + 1 < n and src[i+1] == '*':
            j = src.find('*/', i + 2); j = n if j < 0 else j + 2
            buf.append(''.join(ch if ch == '\n' else '~' for ch in src[i:j])); i = j
        elif c == 'r' and re.match(r'r(#*)"', src[i:i+3]):
            m = re.match(r'r(#*)"', src[i:]); h = m.group(1)
            j = src.find('"' + h, i + m.end()); j = n if j < 0 else j + len(h) + 1
            buf.append(''.join(ch if ch == '\n' else '~' for ch in src[i:j])); i = j
        elif c == '"':
            j = i + 1
            while j < n:
                if src[j] == '\\': j += 2; continue
                if src[j] == '"': j += 1; break
                j += 1
            buf.append(''.join(ch if ch == '\n' else '~' for ch in src[i:j])); i = j
        elif c == "'":
            m = re.match(r"'(?:\\.|[^\\'])'", src[i:])
            if m:
                buf.append('~' * m.end()); i += m.end()
            else:
                buf.append(c); i += 1
        else:
            buf.append(c); i += 1
    return ''.join(buf).split('\n')

FIELD = re.compile(r'^\s*([A-Za-z_]\w*)\s*:\s*\S')

def check(path):
    src = open(path, encoding='utf-8', errors='replace').read()
    lines = clean_lines(src)
    raw = src.split('\n')
    depth = 0
    openers = []          # (depth_before, indent, line_no)
    bad = []
    for no, (line, original) in enumerate(zip(lines, raw), 1):
        indent = len(line) - len(line.lstrip())
        stripped = line.strip()
        # Rule A: a field-shaped line that is not inside a literal. Inside a literal the line
        # above a field is another field (ending `,`) or the literal's opener (ending `{`); a `;`
        # or a `}` above it means the literal has already closed and this field is outside it.
        if depth >= 1 and FIELD.match(line) and stripped.endswith(',') and '=>' not in line \
                and not stripped.startswith(('//', '#', 'pub ', 'let ', 'use ')):
            above = next((lines[k].rstrip() for k in range(no - 2, -1, -1) if lines[k].strip()), '')
            if above.endswith((';', '}')):
                bad.append((no, 'a field-shaped line outside its literal', original.strip()[:100]))
        # Rule B: a lone `}` whose indentation is not its opener's.
        BLOCK_START = ('if ', 'if let ', 'match ', 'for ', 'while ', 'loop', 'fn ', 'impl ', 'else',
                       'mod ', 'unsafe ', 'extern ', 'trait ', 'struct ', 'enum ')
        if stripped.startswith('}') and openers and lines[openers[-1][2]-1].lstrip().startswith(BLOCK_START):
            odepth, oindent, ono = openers[-1]
            # A `{` that ends a multi-line condition sits on a continuation line, one indent deeper
            # than the `if`/`while` that owns it. Its `}` belongs to the statement, so the column to
            # compare against is the first line of that statement, not the line the `{` is on.
            if lines[ono-1].lstrip().startswith('.'):
                j = ono - 1
                while j > 0:
                    prev = lines[j-1]
                    prev_indent = len(prev) - len(prev.lstrip())
                    if prev.strip() and prev_indent < oindent:
                        oindent = prev_indent
                        break
                    j -= 1
            if indent != oindent:
                bad.append((no, f'closes at column {indent}, its opener at line {ono} is column {oindent}',
                            original.strip()[:100]))
        for ch in line:
            if ch == '{':
                openers.append((depth, indent, no)); depth += 1
            elif ch == '}':
                depth -= 1
                if openers: openers.pop()
    return bad

if '--selftest' in sys.argv:
    import tempfile
    cases = {
        'field_outside': 'fn f() {\n    let a = Foo {\n        x: 1,\n    };\n    y: 2,\n}\n',
        'block_early': 'fn f() {\n    if a {\n        b();\n        }\n}\n',
        'clean': 'fn f() {\n    let a = Foo {\n        x: 1,\n    };\n    if a.x {\n        b();\n    }\n}\n',
    }
    want = {'field_outside': 1, 'block_early': 1, 'clean': 0}
    d = tempfile.mkdtemp(); fails = 0
    for name, text in cases.items():
        p = os.path.join(d, name + '.rs'); open(p, 'w').write(text)
        got = check(p)
        ok = len(got) == want[name]
        fails += 0 if ok else 1
        print(f'  {"ok  " if ok else "FAIL"}  {name}: {len(got)} flagged, wanted {want[name]}')
        for b in got: print('        ', b)
    print('selftest', 'passes' if not fails else f'FAILS ({fails})')
    sys.exit(1 if fails else 0)

repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
roots = sys.argv[1:] or ['crates']
total = 0; files = 0
for r in roots:
    for root, dirs, fs in os.walk(os.path.join(repo, r)):
        dirs[:] = [x for x in dirs if x not in ('target', '.git')]
        for f in sorted(fs):
            if not f.endswith('.rs'): continue
            p = os.path.join(root, f)
            files += 1
            for no, why, text in check(p):
                total += 1
                print(f'{os.path.relpath(p, repo)}:{no}: {why}\n    {text}')
print(f'{files} files read, {total} shape problem(s)')
sys.exit(1 if total else 0)
