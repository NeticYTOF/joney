"""Which commands the coverage table cites that no test exercises.

Run from the repo root: python3 scripts/test-gap.py. A command in the table with no test naming it is
the shortlist that stands between a green build and a build that means something.
"""
import os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DOC = os.path.join(ROOT, 'docs', 'whatsapp-web-coverage.md')
corpus = ''
for root, _, files in os.walk(os.path.join(ROOT, 'crates')):
    for f in files:
        if not f.endswith('.rs'):
            continue
        path = os.path.join(root, f)
        text = open(path, encoding='utf-8', errors='replace').read()
        if os.path.basename(root) == 'tests':
            # an integration test: all of it
            corpus += text
            continue
        # a unit test module, and only from `#[cfg(test)]` on: the code above it names every command
        # in its own match arms, which is what made a whole-tree grep say everything was tested.
        cut = text.find('#[cfg(test)]')
        if cut >= 0:
            corpus += text[cut:]

doc = open(DOC, encoding='utf-8', errors='replace').read()
cited = set()
for line in doc.split('\n'):
    if not line.startswith('|') or '---' in line:
        continue
    cells = [c.strip() for c in line.strip('|').split('|')]
    if len(cells) < 3:
        continue
    proof = cells[2]
    for m in re.finditer(r'`([A-Z][A-Za-z]+)`', proof):
        cited.add(m.group(1))

# Only a `Command` variant is a command. The proof cells also name enum values and error codes in
# backticks (`GroupField`, `Unsupported`, `Video`), and counting those as commands invented eight
# gaps that no amount of test writing could close. The filter is printed rather than silent: a check
# that quietly drops rows reads exactly like a check with nothing to say.
proto = open(os.path.join(ROOT, 'crates', 'joney-protocol', 'src', 'lib.rs'),
             encoding='utf-8', errors='replace').read()
start = proto.find('pub enum Command {')
if start < 0:
    sys.exit('no `pub enum Command` in the protocol: this script would count every name as a command')
# Brace counting, not a non-greedy regex: the first version stopped at a `}` that was not the enum's
# and read 11 variants out of 140, so the filter then dropped every real command and the list went
# quiet. A count that is too small is worse than no count.
i = proto.index('{', start); depth = 0; j = i
while j < len(proto):
    if proto[j] == '{': depth += 1
    elif proto[j] == '}':
        depth -= 1
        if depth == 0: break
    j += 1
variants = set(re.findall(r'(?m)^    ([A-Z]\w*)', proto[i+1:j]))
dropped = sorted(c for c in cited if c not in variants)
cited = {c for c in cited if c in variants}
if dropped:
    print('not commands, dropped:', ', '.join(dropped))

# A proof cell names the test that proves it. That only stays true if a rename is caught, so every
# function name a cell names is checked against the tests that exist.
fn_names = set()
for m in re.finditer(r'(?:async )?fn (\w+)\(', corpus):
    fn_names.add(m.group(1))
named = set()
for line in doc.split('\n'):
    if 'tests:' in line:
        named |= set(re.findall(r'`([a-z][a-z0-9_]+)`', line.split('tests:', 1)[1]))
dead = sorted(n for n in named if n not in fn_names)

# The UI spec is what someone builds a screen against. A command the spec never names is a command
# no screen will offer, which is how a spec that stops at 95 commands happens: the surface grew and
# the document did not.
SPEC = os.path.join(ROOT, 'docs', 'ui-spec.md')
if os.path.exists(SPEC):
    spec = open(SPEC, encoding='utf-8', errors='replace').read()
    proto = open(os.path.join(ROOT, 'crates', 'joney-protocol', 'src', 'lib.rs'),
                 encoding='utf-8', errors='replace').read()
    tags = dict(re.findall(r'Command::(\w+)(?:\s*\{[^}]*\})?\s*=>\s*"([a-z_]+)"', proto))
    silent = sorted(t for v, t in tags.items() if t not in spec)
    if silent:
        print('commands the UI spec never names:', len(silent))
        for name in silent:
            print('  ', name)
    else:
        print(f'every command tag ({len(tags)}) appears in the UI spec')

missing = sorted(c for c in cited if f'Command::{c}' not in corpus)
if dead:
    print('proof cells naming a test that is not there:', len(dead))
    for name in dead:
        print('  ', name)
print('cited commands:', len(cited))
print('no test names them:', len(missing))
for c in missing:
    print('  ', c)
