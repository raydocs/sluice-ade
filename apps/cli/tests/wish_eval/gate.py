#!/usr/bin/env python3
"""One exclusive reservation per role. Forward events, retain only measurements."""

import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

MODEL = 'gpt-6.3-astra'
TEST = 'node --test --test-reporter=tap check.js'


def measured(command, receipt):
    start = time.monotonic()
    metrics = dict(cells=0, commands=0, test=False, passed=False, completed=False, usage=None)
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as child:
        for line in child.stdout:
            sys.stdout.buffer.write(line)
            sys.stdout.buffer.flush()
            event = json.loads(line)
            if event['type'] == 'turn.completed':
                metrics['completed'] = True
                metrics['usage'] = event.get('usage')
            if event['type'] != 'item.completed':
                continue
            metrics.setdefault('first_item_s', round(time.monotonic() - start, 3))
            item = event['item']
            if item['type'] == 'agent_message':
                metrics['passed'] = item['text'].strip().split('\n')[0] == 'PASS'
            if item['type'] in ('code_mode', 'code_mode_execution'):
                metrics['cells'] += 1
            if item['type'] == 'command_execution':
                metrics['commands'] += 1
                cmd = item.get('command', '')
                output = item.get('aggregated_output', '')
                if cmd == TEST or cmd.endswith(' -lc ' + shlex.quote(TEST)):
                    metrics['test'] = bool(item.get('exit_code') == 0 and re.search(r'^# pass 1$', output, re.M))
        metrics.update(seconds=round(time.monotonic() - start, 3), exit=child.wait())
    receipt.write_text(json.dumps(metrics))
    return metrics['exit']


def main(args):
    real = os.environ.pop('EVAL_BIN')
    state = Path(os.environ.pop('EVAL_STATE'))
    phase = os.environ.pop('EVAL_PHASE')
    if args == ['login', 'status']:
        os.execv(real, [real, *args])
    if not args or args[0] != 'exec' or args[-1] != '-':
        return 90
    sandbox = args[args.index('--sandbox') + 1]
    if sandbox not in ('workspace-write', 'read-only'):
        return 90
    role = 'writer' if sandbox == 'workspace-write' else 'reviewer'
    if phase == 'export' and role == 'reviewer':
        role = 'report'
    if role not in phase.split(',') and not (phase == 'export' and role == 'report'):
        (state / ('refused-' + role)).touch()
        return 90
    try:
        (state / role).touch(exist_ok=False)
    except FileExistsError:
        (state / ('duplicate-' + role)).touch()
        return 91
    command = [real, 'exec', '--ignore-user-config', '--json', '--ephemeral', '--model', MODEL,
               '--sandbox', sandbox, '-c', 'model_provider="openai"', '-c', 'forced_login_method="chatgpt"',
               '-c', 'features.multi_agent=false', '-c', 'features.multi_agent_v2=false',
               '-c', 'model_reasoning_effort="medium"', '-c', 'web_search="disabled"', '-c', 'features.apps=false',
               '-c', 'sandbox_workspace_write.exclude_tmpdir_env_var=true',
               '-c', 'sandbox_workspace_write.exclude_slash_tmp=true']
    if role == 'reviewer':
        command.extend(['-c', 'tool_output_token_limit=2048'])
    # Wish creates a process group for each gate. Register it before starting Codex.
    active = state / 'active'
    active.write_text(str(os.getpgrp()))
    try:
        if (state / 'cancelled').exists():
            return 124
        if os.getpid() != os.getsid(0) and os.getppid() != os.getsid(0):
            return 93
        return measured([*command, '-'], state / (role + '.json'))
    finally:
        active.unlink(missing_ok=True)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
