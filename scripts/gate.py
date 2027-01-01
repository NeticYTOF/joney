"""Run the gate checks without holding the relay open.

  python scripts/gate.py start check   -> detached: the seven checks, then `cargo check --tests --workspace`
  python scripts/gate.py start bridge  -> detached: `cargo test -p joney-bridge`
  python scripts/gate.py start daemon  -> detached: `cargo test -p joney-daemon`
  python scripts/gate.py start full    -> detached: build the workspace, then `cargo test --workspace`
  python scripts/gate.py status NAME   -> tail of the log plus RUNNING / DONE exit=N
  python scripts/gate.py selftest      -> proves a failing stage stops the run, before anyone trusts the gate

This file lives in the repository because it is the only record of which stage proves which test,
and a gate in an agent's scratch directory dies with the scratch directory. The per-test mapping and
the expected counts are in the window plan; the reason every cargo command here names `--workspace`
rather than a list of packages is in the note above `check`.

Jobs are capped at 2: the 31 Dec 21:46 run died with rustc-LLVM out of memory
while the daemon's lib and test binary were being code-generated at once.
"""
import subprocess, sys, os, time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LOGDIR = os.path.join(REPO, 'target', 'agent', 'logs')
os.makedirs(LOGDIR, exist_ok=True)

# Before any build: every `Command::X { .. }` literal's field names against the enum. Nothing
# compiles while he is playing, so a wrong field name in a test waits for this window to surface.
# Proof it can fail: `python scripts/proto-fields.py --selftest` walks four literals and reports
# `Command::CallAnswer { id: .. }` as `missing call_id; not a field: id`, which is the mistake that
# cost two commits on 1 Jan. A check never shown to fail is worth less than nothing.
PROTO = [sys.executable, os.path.join(REPO, 'scripts', 'proto-fields.py')]
# And every bridge route against every client method and every fake entry, so the "no client method"
# list is re-derived at the window instead of quoted from the night it was written. Its 18 entries are
# deliberate: the five call routes, nine device proxy/passkey/webhook routes, the single-device read,
# and the group participants CSV export. It also prints the routes the client calls that the fake
# cannot answer, which should be none.
ROUTE = [sys.executable, os.path.join(REPO, 'scripts', 'route-diff.py')]
# And every `asked`/`refuses` route in a test against the patterns the fake records. `asked()` compares
# exactly and the fake records the pattern, so a literal path is a failing lookup, not a weak one: that
# cost three tests in one night, and the selftest here proves the check catches it.
FAKE = [sys.executable, os.path.join(REPO, 'scripts', 'fake-routes.py')]
# And every .rs file is brace-balanced, counted the way the compiler counts: strings, char literals,
# comments and raw strings skipped. A crude counter aborted two patch scripts tonight on a `'{'` in a
# string; this one found a test file that could never have compiled, which nothing else would have
# said until the window opened.
BRACES = [sys.executable, os.path.join(REPO, 'scripts', 'braces.py')]
# And every .rs under a crate's src is declared by a `mod` or named as a Cargo target. A file nobody
# declares is not compiled: its tests are never collected, and every count that says how many tests
# there are goes quietly wrong. `joney-sidecar`'s two binaries are the case that made this necessary -
# they are declared, in Cargo.toml rather than in lib.rs, and the check has to know both.
MODS = [sys.executable, os.path.join(REPO, 'scripts', 'mods.py')]
# Proof it can fail: --selftest flags a call with one argument too many and passes a correct one.
ARITY = [sys.executable, os.path.join(REPO, 'scripts', 'arity.py')]
# Proof it can fail: --selftest flags one stray field and one block closed a level early.
SHAPE = [sys.executable, os.path.join(REPO, 'scripts', 'shape.py')]

STAGES = {
    # `--workspace`, not three crates: a test target in a crate this list does not name is never
    # compiled, so its tests are never collected and every count that says how many there are goes
    # quietly wrong. `cargo check --tests` compiles test code; `cargo build` does not.
    'check': [BRACES, MODS, PROTO, ROUTE, FAKE, ARITY, SHAPE, ['cargo', 'check', '--tests', '--workspace']],
    'daemon': [['cargo', 'test', '-p', 'joney-daemon']],
 'bridge': [['cargo', 'test', '-p', 'joney-bridge']],
    # The whole workspace, and the build first: `joney`'s logging test runs the real binary, so the
    # binaries have to exist before it. Every crate is named by `--workspace` rather than listed by
    # hand, because the hand-written list is how `joney-sidecar` and `joney` came to have tests no
    # stage ever compiled.
    'full': [
        BRACES,
        MODS,
        PROTO,
        ROUTE,
        FAKE,
        ARITY,
        SHAPE,
        ['cargo', 'build', '--workspace'],
        ['cargo', 'test', '--workspace'],
    ],
}

def logpath(name):
    return os.path.join(LOGDIR, name + '.log')

def chain(name):
    env = dict(os.environ)
    env['CARGO_BUILD_JOBS'] = '1'
    # No debug info: it is the bulk of what rustc allocates, and the window is
    # shared with two other builds tonight.
    env['CARGO_PROFILE_DEV_DEBUG'] = '0'
    env.pop('RUSTFLAGS', None)
    with open(logpath(name), 'wb') as log:
        for i, cmd in enumerate(STAGES[name], 1):
            log.write(f'\n=== stage {i}/{len(STAGES[name])}: {" ".join(cmd)} (jobs=1)\n'.encode())
            log.flush()
            # CREATE_NO_WINDOW, not just a detached parent: this process has no console, and
            # a console program started without one gets a brand new visible window - which is
            # exactly what the console watcher caught at 05:53 and 05:56 on 1 January
            # (`~/.instinct/logs/console-watch.log`, opener named as gate.py). He asked for no
            # flashing terminals; the build must not open one either. Output already goes to
            # the log file, so nothing is lost by having no console to write to.
            r = subprocess.run(cmd, cwd=REPO, stdout=log, stderr=subprocess.STDOUT, env=env,
                               creationflags=0x08000000)
            log.write(f'=== stage {i} exit={r.returncode}\n'.encode())
            log.flush()
            if r.returncode != 0:
                log.write(b'=== stopping: stage failed\n')
                break
        log.write(f'=== ALL DONE {time.strftime("%Y-%m-%d %H:%M:%S")}\n'.encode())

def start(name):
    if len(sys.argv) > 3 and sys.argv[3] == '_chain':
        chain(name)
        return
    open(logpath(name), 'wb').close()
    flags = 0x00000008 | 0x00000200  # DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
    subprocess.Popen([sys.executable, os.path.abspath(__file__), 'start', name, '_chain'],
                     cwd=REPO, creationflags=flags,
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    print('started', name, '->', logpath(name))

def status(name):
    p = logpath(name)
    if not os.path.exists(p):
        print('no log for', name); return
    data = open(p, 'rb').read().decode('utf-8', 'replace')
    lines = data.splitlines()
    print('\n'.join(lines[-45:]))
    print('---')
    if 'ALL DONE' in data:
        print('DONE:', data[data.rfind('=== ALL DONE'):].strip())
    elif 'stopping: stage failed' in data:
        print('FAILED: a stage exited non-zero (see above)')
    else:
        print('RUNNING')

def selftest():
    """A stage that fails must stop the run.

    The gate is only worth its first failure: if `chain` kept going, a failing field check would buy
    nothing and the window would spend its minutes on a build that cannot pass. This runs two stages
    where the first exits 3 and the second writes a marker, and fails if the marker exists.
    """
    marker = os.path.join(LOGDIR, 'selftest-marker')
    if os.path.exists(marker):
        os.remove(marker)
    STAGES['selftest'] = [
        [sys.executable, '-c', 'raise SystemExit(3)'],
        [sys.executable, '-c', 'open(%r, "w").write("ran")' % marker],
    ]
    chain('selftest')
    data = open(logpath('selftest'), 'rb').read().decode('utf-8', 'replace')
    ran = os.path.exists(marker)
    stopped = 'stopping: stage failed' in data
    print('stage two ran:', ran)
    print('stopped at the failure:', stopped)
    if ran or not stopped:
        print('SELFTEST FAILS: a failing stage did not stop the run')
        return 1
    print('selftest passes')
    return 0

if __name__ == '__main__':
    if sys.argv[1] == 'selftest':
        raise SystemExit(selftest())
    {'start': start, 'status': status}[sys.argv[1]](sys.argv[2])
