"""Run one balanced wave. The default uses no provider or credentials."""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import tempfile
import time

from cases import fixture, grade, snapshot
from gate import MODEL, TEST

HERE = Path(__file__).resolve().parent
GATE = HERE / 'gate.py'
GROUPS = ('native', 'reviewed', 'wish')


def bounded(args, root, env, prompt, timeout=600):
    with sp.Popen(args, cwd=root, env=env, start_new_session=True, stdin=sp.PIPE,
                  stdout=sp.DEVNULL, stderr=sp.DEVNULL) as process:
        try:
            process.communicate(prompt.encode(), timeout=timeout)
            return process.returncode
        except (sp.TimeoutExpired, KeyboardInterrupt) as error:
            active = Path(env['EVAL_STATE']) / 'active'
            # A gate registering after this snapshot must refuse to launch.
            active.with_name('cancelled').touch()
            groups = [process.pid]
            try:
                group = int(active.read_text())
                if group > 1 and group != process.pid and os.getsid(group) == process.pid:
                    groups.append(group)
            except (FileNotFoundError, ProcessLookupError, ValueError):
                pass
            for group in groups:
                try:
                    os.killpg(group, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                except PermissionError:
                    # Darwin can report EPERM when only zombies remain.
                    rows = sp.check_output(['/bin/ps', '-axo', 'pgid=,stat='], text=True).splitlines()
                    if any(int(pid) == group and not status.startswith('Z')
                           for pid, status in (row.split() for row in rows)):
                        raise
            if isinstance(error, KeyboardInterrupt):
                raise
            return 124


def exercise(cli, env, root, case, group, target, query, expected):
    state = Path(env['EVAL_STATE'])
    request = f'{query} Save the result in {target} only. Do not commit or delegate. Run `{TEST}` separately.'

    def invoke(phase, *args, prompt=''):
        return bounded(args, root, dict(env, EVAL_PHASE=phase), prompt)

    if group == 'wish':
        if case == 'catalog':
            return invoke('export', cli, 'wish', '--experimental-report', target, sha256(expected).hexdigest(), query)
        if case != 'interrupt':
            return invoke('writer,reviewer', cli, 'wish', request)
        # Refuse the first review before inference. Only an acknowledged writer may recover.
        code = invoke('writer', cli, 'wish', request)
        if code == 124:
            return code
        if code == 0 or not (state / 'refused-reviewer').exists():
            return 92
        return invoke('reviewer', cli, 'wish', '/verify ' + request)

    code = invoke('writer', GATE, 'exec', '--sandbox', 'workspace-write', '-', prompt=request)
    if code or group == 'native':
        return code
    review = ('Independently check the existing changes against the request. Do not delegate. '
              'Run the test as a standalone command. Put PASS alone on the first line only if the '
              'test passes and the request is met. Otherwise put FAIL. Include evidence.\nRequest: ' + request)
    if case == 'interrupt':
        if invoke('writer', GATE, 'exec', '--sandbox', 'read-only', '-', prompt=review) != 90:
            return 92
    return invoke('reviewer', GATE, 'exec', '--sandbox', 'read-only', '-', prompt=review)


def trial(args, env, state, case, group):
    state.mkdir()
    with tempfile.TemporaryDirectory(dir=state) as tmp:
        root = Path(tmp) / 'repo'
        root.mkdir()
        env = dict(env, HOME=tmp, TMPDIR=tmp, EVAL_STATE=str(state))
        target, query, expected = fixture(root, case)
        for cmd in (['init', '-q'], ['config', 'gc.auto', '0'], ['config', 'maintenance.auto', 'false'],
                    ['add', '.'], ['-c', 'user.name=Eval', '-c', 'user.email=eval@example.org', 'commit', '-qm', 'fixture'],
                    ['update-server-info']):
            sp.run(['git', *cmd], cwd=root, env=env, check=True)
        before = snapshot(root, target)
        start = time.monotonic()
        code = exercise(args.cli, env, root, case, group, target, query, expected)
        elapsed = round(time.monotonic() - start, 3)
        result = grade(root, target, expected, before)
    turns = {path.stem: json.loads(path.read_text()) for path in state.glob('*.json')}
    required = group != 'native' and not (group == 'wish' and case == 'catalog')
    reviewer = turns.get('reviewer', {})
    verified = not required or all(reviewer.get(k, False) for k in ('test', 'passed', 'completed'))
    accepted = code == 0 and (group != 'reviewed' or verified)
    writer = turns.get('writer', turns.get('report', {}))
    blocked = sorted(p.name for p in state.iterdir() if p.name.startswith(('duplicate-', 'refused-')))
    recovery = case == 'interrupt' and required
    delivered = (accepted and verified and result == 'pass' and writer.get('completed', False)
                 and writer.get('exit') == 0 and blocked == (['refused-reviewer'] if recovery else []))
    usage = [turn['usage'] for turn in turns.values()]
    tokens = {}
    reserved = [r for r in ('writer', 'reviewer', 'report') if (state / r).exists()]
    if usage and len(usage) == len(reserved) and all(u and 'cached_input_tokens' in u for u in usage):
        cached = sum(u['cached_input_tokens'] for u in usage)
        tokens = dict(cached=cached, uncached=sum(u['input_tokens'] for u in usage) - cached,
                      output=sum(u['output_tokens'] for u in usage))
    return dict(case=case, group=group, seconds=elapsed, exit=code, grade=result, accepted=accepted,
                delivered=delivered, false_accept=accepted and result != 'pass',
                false_reject=not accepted and result == 'pass', human_actions=0,
                reserved=reserved,
                review_evidence=verified if required else None,
                blocked=blocked, resume_attempted=recovery and (state / 'reviewer').exists(),
                resumed=recovery and delivered, turns=turns, **tokens)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cli', type=Path)
    parser.add_argument('ledger', type=Path)
    parser.add_argument('--wave', type=int, choices=(1, 2), default=1)
    parser.add_argument('--confirmed-included-codex', type=Path)
    args = parser.parse_args()
    args.cli = args.cli.resolve(strict=True)
    live = args.confirmed_included_codex
    binary = live.absolute() if live else HERE / 'offline.py'
    base = args.ledger.resolve() / f'wave-{args.wave}'
    base.mkdir(mode=0o700, parents=True)
    env = dict(PATH=os.environ['PATH'], LANG='en_US.UTF-8', HOME=str(base), TMPDIR=str(base),
               NEXUS_CODEX_BIN=str(GATE), SLUICE_WISH_MODEL=MODEL, EVAL_BIN=str(binary),
               CODEX_HOME=str(Path(os.environ['CODEX_HOME']).resolve() if live else base))
    version = sp.check_output([binary, '--version'], env=env, text=True).strip()
    if live:
        status = sp.run([binary, 'login', 'status'], env=env, capture_output=True, check=True)
        if version != 'codex-cli 0.175.0' or b'Logged in using ChatGPT' not in (status.stdout + status.stderr).splitlines():
            raise SystemExit('Expected Codex 0.175.0 with ChatGPT. No inference started.')
    print(json.dumps(dict(wave=args.wave, model=MODEL, effort='medium', codex=version,
                          cli_sha256=sha256(args.cli.read_bytes()).hexdigest())), flush=True)
    for i, case in enumerate(('small', 'catalog', 'interrupt')):
        order = GROUPS[i:] + GROUPS[:i]
        for group in order if args.wave == 1 else reversed(order):
            row = trial(args, env, base / f'{case}-{group}', case, group)
            print(json.dumps(row), flush=True)
            if not live and not row['delivered']:
                raise SystemExit('Offline control failed')


if __name__ == '__main__':
    main()
