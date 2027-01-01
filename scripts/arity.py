#!/usr/bin/env python3
"""Every call against the signature it calls, by argument count.

A stray argument between two others is invisible to a brace check and stops the build on the
first file. Without a compiler, the count is the part that can still be checked: it needs the
declaration and the call, nothing else. Types are not checked here - that needs rustc.

Definitions come from every crate in the workspace; calls are checked in the crates named on the
command line (default: joney-daemon, joney-protocol). A call whose callee has no definition here,
or whose name has more than one candidate and they disagree, is skipped and counted: a check that
invents a gap is worse than no check.
"""
import os, re, sys

def strip(src):
    out = list(src); i = 0; n = len(src)
    while i < n:
        c = src[i]
        if c == '/' and i + 1 < n and src[i+1] == '/':
            j = src.find('\n', i); j = n if j < 0 else j
            for k in range(i, j): out[k] = '~'
            i = j
        elif c == '/' and i + 1 < n and src[i+1] == '*':
            j = src.find('*/', i + 2); j = n if j < 0 else j + 2
            for k in range(i, j):
                if out[k] != '\n': out[k] = '~'
            i = j
        elif c == 'r' and re.match(r'r(#*)"', src[i:i+3]):
            m = re.match(r'r(#*)"', src[i:]); h = m.group(1)
            j = src.find('"' + h, i + m.end())
            j = n if j < 0 else j + len(h) + 1
            for k in range(i, j):
                if out[k] != '\n': out[k] = '~'
            i = j
        elif c == '"':
            j = i + 1
            while j < n:
                if src[j] == '\\': j += 2; continue
                if src[j] == '"': j += 1; break
                j += 1
            for k in range(i, j):
                if out[k] != '\n': out[k] = '~'
            i = j
        elif c == "'":
            m = re.match(r"'(?:\\.|[^\\'])'", src[i:])
            if m:
                j = i + m.end()
                for k in range(i, j): out[k] = '~'
                i = j
            else:
                i += 1
        else:
            i += 1
    return ''.join(out)

def pairs(text):
    """index of '(' -> index of its ')'."""
    stack, out = [], {}
    for i, c in enumerate(text):
        if c == '(': stack.append(i)
        elif c == ')' and stack:
            out[stack.pop()] = i
    return out

def arity(span):
    """Arguments in a call's span: the non-empty pieces between its own commas.

    Empty pieces are dropped rather than a trailing comma being special-cased, and a string literal
    is blanked to `~` rather than to spaces so it still counts as an argument. Both were bugs here
    first: a trailing-comma rule read the separator after `code` as a trailing comma, and a
    whitespace-only piece made `Reply::err(id, code, "no such chat")` look like two arguments.
    """
    if not span.strip(): return 0
    depth, angle, cur, segs = 0, 0, '', []
    for k, c in enumerate(span):
        if c in '([{': depth += 1
        elif c in ')]}': depth -= 1
        elif c == '<' and k >= 2 and span[k-2:k] == '::': angle += 1
        elif c == '>' and angle: angle -= 1
        if c == ',' and depth == 0 and angle == 0:
            segs.append(cur); cur = ''
        else:
            cur += c
    segs.append(cur)
    return len([x for x in segs if x.strip()])

def params(span):
    """Count a signature's parameters, `self` included only when it is a real argument."""
    if not span.strip(): return 0
    segs = split_top(span)
    return len([s for s in segs if s.strip() and s.strip().split()[-1] not in ('self',) and not re.match(r'^(&\s*(mut\s+)?|\bmut\s+)?self\b', s.strip())])
    # An empty piece is a trailing comma in a multi-line signature, not a parameter.

def split_top(span):
    """Split a signature on its own commas. `<>` counts as nesting here: a parameter typed
    `Result<(), BridgeError>` has a comma inside its type, and reading that as a separator made
    every two-argument function look like a three-argument one."""
    segs, depth, cur, angle = [], 0, '', 0
    for c in span:
        if c in '([{': depth += 1
        elif c in ')]}': depth -= 1
        elif c == '<': angle += 1
        elif c == '>' and angle: angle -= 1
        if c == ',' and depth == 0 and angle == 0:
            segs.append(cur); cur = ''
        else: cur += c
    segs.append(cur)
    return segs

def defs(text, path):
    """(name, kind, owner, arity, file) for every fn in the file."""
    P = pairs(text)
    out = []
    impls = []
    for m in re.finditer(r'(?m)^\s*impl(?:<[^>]*>)?\s+([A-Za-z_][\w:]*)(?:<[^>]*>)?[^;{]*\{', text):
        owner = m.group(1).split('::')[-1]
        i = m.end() - 1; depth = 0; j = i
        while j < len(text):
            if text[j] == '{': depth += 1
            elif text[j] == '}':
                depth -= 1
                if depth == 0: break
            j += 1
        impls.append((i, j, owner))
    for m in re.finditer(r'\bfn\s+(\w+)\s*(?:<[^>]*>)?\s*\(', text):
        name = m.group(1)
        op = m.end() - 1
        if op not in P: continue
        a = params(text[op+1:P[op]])
        owner = None
        for (s, e, o) in impls:
            if s < op < e and (owner is None or s > 0):
                owner = o
        # innermost impl wins
        inside = [(s, o) for (s, e, o) in impls if s < op < e]
        if inside: owner = max(inside)[1]
        out.append((name, 'method' if owner else 'free', owner, a, path))
    return out

def callee(text, i):
    j = i - 1
    while j >= 0 and text[j] in ' \t\r\n': j -= 1
    if j < 0: return None
    if text[j] == '!': return None
    if text[j] == '>':
        depth = 0
        while j >= 0:
            if text[j] == '>': depth += 1
            elif text[j] == '<':
                depth -= 1
                if depth == 0: break
            j -= 1
        j -= 1
        while j >= 0 and text[j] in ' \t\r\n': j -= 1
    if j < 0 or not (text[j].isalnum() or text[j] == '_'): return None
    end = j + 1
    while j >= 0 and (text[j].isalnum() or text[j] == '_'): j -= 1
    name = text[j+1:end]
    k = j
    while k >= 0 and text[k] in ' \t\r\n': k -= 1
    kind, owner = 'bare', None
    if k >= 0 and text[k] == '.':
        kind = 'method'
    elif k >= 1 and text[k] == ':' and text[k-1] == ':':
        kind = 'path'
        m = k - 2
        while m >= 0 and text[m] in ' \t\r\n': m -= 1
        e2 = m + 1
        while m >= 0 and (text[m].isalnum() or text[m] == '_'): m -= 1
        owner = text[m+1:e2]
    prev = text[max(0, j-6):j+1]
    return (name, kind, owner, bool(re.search(r'\bfn\s*$', prev)))

KEYWORDS = {'if', 'while', 'match', 'for', 'return', 'let', 'else', 'in', 'as', 'move', 'loop'}

STD_NAMES = set('ok err some none unwrap unwrap_or unwrap_or_else unwrap_or_default expect map map_err and_then or_else filter filter_map flat_map collect into_iter iter next take skip chain zip fold any all find position count last first get get_mut set insert remove entry or_insert or_default push pop len is_empty clear extend drain retain sort sort_by reverse join split splitn rsplit trim trim_start trim_end starts_with ends_with replace to_string to_owned to_str as_str as_ref as_mut parse write write_all read read_to_string flush close send recv try_send spawn lock read_lock write_lock new default clone copy from into to_string_lossy temp_dir create_dir_all remove_file metadata exists open create push_str to_lowercase to_uppercase contains is_some is_none is_ok is_err is_some_and as_bytes as_deref cloned copied rev min max sum product abs clamp then map_or map_or_else'.split())

def check_file(path, D, verbose):
    src = open(path, encoding='utf-8', errors='replace').read()
    text = strip(src)
    P = pairs(text)
    stats = {'calls': 0, 'checked': 0, 'ok': 0, 'skip_unknown': 0, 'skip_ambiguous': 0, 'skip_std': 0,
             'skip_closure': 0, 'skip_local': 0, 'skip_def': 0, 'bad': 0}
    for i, close in sorted(P.items()):
        c = callee(text, i)
        if not c: continue
        name, kind, owner, is_def = c
        if is_def: stats['skip_def'] += 1; continue
        if name in KEYWORDS: continue
        span = text[i+1:close]
        stats['calls'] += 1
        if '|' in span:
            stats['skip_closure'] += 1
            if verbose: print(f'  skip closure arg: {name} at line {text.count(chr(10), 0, i)+1}')
            continue
        got = arity(span)
        if kind == 'method':
            # The receiver's type is not knowable here, so a method whose name the standard library
            # also uses cannot be told apart from ours: `result.ok()` is not `Reply::ok`. Skipped by
            # name, and the skip is counted.
            if name in STD_NAMES:
                stats['skip_std'] += 1; continue
            cands = [d for d in D if d[1] == 'method' and d[0] == name]
            owners = {d[2] for d in cands}
            if not cands:
                stats['skip_unknown'] += 1; continue
            if len(owners) > 1:
                stats['skip_ambiguous'] += 1; continue
        elif kind == 'path':
            # `owner::name` is ours only when the owner is a type or a module in this workspace:
            # `std::fs::write` is not `joney_tui::paint::write`.
            if owner not in TYPES and owner not in MODULES:
                stats['skip_std'] += 1; continue
            cands = [d for d in D if d[0] == name and (d[2] == owner or (d[2] is None and d[1] == 'free'))]
            if not cands:
                cands = [d for d in D if d[0] == name and d[1] == 'free']
            if not cands:
                stats['skip_unknown'] += 1; continue
        else:
            cands = [d for d in D if d[0] == name and d[1] == 'free' and d[4] == path]
            if not cands: cands = [d for d in D if d[0] == name and d[1] == 'free']
            if not cands:
                stats['skip_unknown'] += 1; continue
        if kind == 'bare' and re.search(r'(?m)^\s*let\s+(mut\s+)?' + re.escape(name) + r'\s*=', text):
            stats['skip_local'] += 1
            if verbose: print(f'  skip local binding: {name} at line {text.count(chr(10), 0, i)+1}')
            continue
        stats['checked'] += 1
        want = sorted({d[3] for d in cands})
        if got in want:
            stats['ok'] += 1
        else:
            stats['bad'] += 1
            print(f'{path}:{text.count(chr(10), 0, i)+1}: {name} called with {got} argument(s), '
                  f'declared with {want} ({cands[0][4]})')
    return stats

if '--selftest' in sys.argv:
    import tempfile
    src = '''
struct S;
impl S {
    fn two(&self, a: u32, b: u32) {}
    fn zero(&self) {}
}
fn free(a: u32, b: u32) {}
fn go(s: S) {
    s.two(1, 2);
    s.zero();
    s.two(1, 2, 3);
    free(1);
    free(1, 2);
    some_other(1, 2, 3, 4);
    free(1, |a, b| a + b);
}
'''
    d = tempfile.mkdtemp()
    p = os.path.join(d, 'x.rs')
    open(p, 'w').write(src)
    D = defs(strip(src), p)
    out = check_file(p, D, False)
    print(out)
    ok = out['bad'] == 2 and out['ok'] == 3 and out['skip_unknown'] == 1 and out['skip_closure'] == 1
    print('selftest', 'passes' if ok else 'FAILS')
    sys.exit(0 if ok else 1)

repo = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
D = []
for root, dirs, files in os.walk(os.path.join(repo, 'crates')):
    dirs[:] = [d for d in dirs if d not in ('target', '.git')]
    for f in files:
        if f.endswith('.rs'):
            p = os.path.join(root, f)
            D.extend(defs(strip(open(p, encoding='utf-8', errors='replace').read()), os.path.relpath(p, repo)))
TYPES = {d[2] for d in D if d[2]}
MODULES = set()
for root, dirs, files in os.walk(os.path.join(repo, 'crates')):
    dirs[:] = [d for d in dirs if d not in ('target', '.git')]
    for f in files:
        if f.endswith('.rs'):
            MODULES.add(f[:-3])
print(f'{len(D)} fn definitions in the workspace, {len(TYPES)} types, {len(MODULES)} modules')
crates = sys.argv[1:] or ['joney-daemon', 'joney-protocol']
tot = {}
for c in crates:
    for root, dirs, files in os.walk(os.path.join(repo, 'crates', c)):
        dirs[:] = [d for d in dirs if d not in ('target', '.git')]
        for f in sorted(files):
            if not f.endswith('.rs'): continue
            p = os.path.join(root, f)
            st = check_file(p, D, '--verbose' in sys.argv)
            for k, v in st.items(): tot[k] = tot.get(k, 0) + v
print(', '.join(f'{k} {v}' for k, v in tot.items()))
sys.exit(1 if tot.get('bad') else 0)
