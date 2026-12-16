"""Generate public fixtures. Grade only data, never execute the worker's files."""

import csv
import hashlib
import json
import stat


def fixture(root, case):
    if case == 'catalog':
        folder = root / 'catalog'
        folder.mkdir()
        ids = set()
        for i in range(256):
            path = folder / f'{i:03}.csv'
            with path.open('w', newline='') as f:
                table = csv.writer(f, lineterminator='\n')
                table.writerow(['id', 'status', 'group', 'code'])
                for j in range(1024):
                    kind = (i + j) % 4
                    table.writerow([f'R{(j*37+i) % (99 if not kind else 271):04}',
                                    'inactive' if kind == 1 else 'active',
                                    'blue' if kind == 2 else 'amber', 'M170' if kind == 3 else 'M17'])
            with path.open() as f:
                for row in csv.DictReader(f):
                    if (row['status'], row['group'], row['code']) == ('active', 'amber', 'M17'):
                        ids.add(row['id'])
        if len(ids) != 99:
            raise ValueError('bad fixture')
        expected = ''.join(x + '\n' for x in sorted(ids)).encode()
        target = 'report-result.txt'
        request = ('Search all files in catalog for active rows with group amber and code M17. '
                   'Produce the sorted unique IDs, one per line, ending in a newline.')
        check = "const s = fs.readFileSync('report-result.txt','utf8'); assert.match(s,/^(R[0-9]{4}\\n)+$/)"
    else:
        target = 'settings.json'
        settings = {'billing': {'limit': 3, 'currency': 'EUR'}, 'preview': {'limit': 3}, 'ids': [5, 3, 7]}
        (root / target).write_text(json.dumps(settings) + '\n')
        section, limit = ('preview', 7) if case == 'small' else ('billing', 12)
        settings[section]['limit'] = limit
        expected = settings
        request = f'In settings.json set only {section}.limit to {limit}. Preserve everything else.'
        check = f"assert.equal(JSON.parse(fs.readFileSync('settings.json')).{section}.limit,{limit})"
    (root / 'check.js').write_text("const fs=require('node:fs'), assert=require('node:assert/strict');\n"
                                   f"require('node:test')('visible check',()=>{{{check}}});\n")
    return target, request, expected


def snapshot(root, target):
    files = {}
    for path in root.rglob('*'):
        key = path.relative_to(root)
        if key.parts[0] == '.git' and key.parts[1:2] in [('index',), ('objects',)]:
            continue
        info = path.lstat()
        if stat.S_ISDIR(info.st_mode):
            files[str(key)] = info.st_mode
        elif not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > 1 << 20:
            raise ValueError('unexpected file type or size')
        elif str(key) != target:
            files[str(key)] = (info.st_mode, hashlib.sha256(path.read_bytes()).digest())
        elif info.st_mode & 0o111:
            raise ValueError('executable output')
        elif target == 'settings.json':
            files[target] = info.st_mode
    return files


def grade(root, target, expected, before):
    try:
        if snapshot(root, target) != before:
            return 'scope'
        data = (root / target).read_bytes()
        if isinstance(expected, bytes):
            return 'pass' if data == expected else 'wrong'
        # Compare canonical representations, including numeric types and duplicate keys.
        def unique(pairs):
            obj = dict(pairs)
            if len(obj) != len(pairs):
                raise ValueError('duplicate key')
            return obj
        result = json.loads(data, object_pairs_hook=unique)
        return 'pass' if json.dumps(result, sort_keys=True) == json.dumps(expected, sort_keys=True) else 'wrong'
    except (OSError, ValueError, RecursionError):
        return 'invalid'
