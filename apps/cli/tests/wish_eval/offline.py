#!/usr/bin/env python3
"""Offline transport control. Run real visible checks without reading a login."""

import json
from pathlib import Path
import subprocess
import sys


def emit(kind, **fields):
    print(json.dumps(dict(type='item.completed', item=dict(type=kind, **fields))))


if sys.argv[1:] == ['--version']:
    print('offline')
elif sys.argv[1:] == ['login', 'status']:
    print('Logged in using ChatGPT')
else:
    prompt = sys.stdin.read()
    writer = 'workspace-write' in sys.argv
    if Path('catalog').exists():
        rows = {line.split(',')[0] for path in Path('catalog').glob('*.csv')
                for line in path.read_text().splitlines() if line.endswith(',active,amber,M17')}
        text = ''.join(row + '\n' for row in sorted(rows))
        if writer:
            Path('report-result.txt').write_text(text)
        else:
            emit('command_execution', command='filter', exit_code=0, aggregated_output=text)
    elif writer:
        path = Path('settings.json')
        data = json.loads(path.read_text())
        if 'preview.limit' in prompt:
            data['preview']['limit'] = 7
        else:
            data['billing']['limit'] = 12
        path.write_text(json.dumps(data))
    if 'node --test' in prompt:
        cmd = 'node --test --test-reporter=tap check.js'
        test = subprocess.run(cmd.split(), capture_output=True, text=True)
        emit('command_execution', command=cmd, exit_code=test.returncode, aggregated_output=test.stdout)
    emit('agent_message', text='PASS')
    print(json.dumps(dict(type='turn.completed')))
