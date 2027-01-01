"""Which commands the coverage table cites that no test exercises.

Run from the repo root: python3 scripts/test-gap.py. A command in the table with no test naming it is
the shortlist that stands between a green build and a build that means something.
"""
import os, re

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

missing = sorted(c for c in cited if f'Command::{c}' not in corpus)
print('cited commands:', len(cited))
print('no test names them:', len(missing))
for c in missing:
    print('  ', c)
