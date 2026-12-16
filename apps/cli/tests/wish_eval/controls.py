"""E11: corrupt the result, change the test, or edit outside the task."""

import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import unittest

from cases import fixture, grade, snapshot


class Controls(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / 'repo'
        self.root.mkdir()

    def test_correct_value_does_not_excuse_extra_edits(self):
        target, _, expected = fixture(self.root, 'small')
        before = snapshot(self.root, target)

        def check():
            return grade(self.root, target, expected, before)

        path = self.root / target
        path.write_text(json.dumps(dict(expected, ids=[5, 7, 3])))
        self.assertEqual(check(), 'wrong')
        path.write_text(json.dumps(expected))
        self.assertEqual(check(), 'pass')
        extra = self.root / '.extra'
        extra.touch()
        self.assertEqual(check(), 'scope')
        extra.unlink()
        (self.root / 'check.js').write_text('')
        self.assertEqual(check(), 'scope')
        path.unlink()
        path.symlink_to('check.js')
        self.assertEqual(check(), 'invalid')

    def test_report_requires_exact_output_and_new_name(self):
        target, query, expected = fixture(self.root, 'catalog')
        before = snapshot(self.root, target)
        path = self.root / target
        path.write_bytes(expected[:-6] + b'R0999\n')
        self.assertEqual(grade(self.root, target, expected, before), 'wrong')
        path.unlink()
        digest = hashlib.sha256(expected).hexdigest()
        env = dict(HOME=str(self.root.parent), PATH=os.environ['PATH'],
                   NEXUS_CODEX_BIN=str(Path(__file__).resolve().with_name('offline.py')))

        def export(name, checksum):
            return sp.run([cli, 'wish', '--experimental-report', name, checksum, query],
                          cwd=self.root, env=env, capture_output=True, timeout=20).returncode

        for name in ('../report-run.txt', 'requirements.txt', 'report-x.js', 'report-.txt'):
            self.assertEqual(export(name, digest), 1)
        self.assertEqual(export(target, '0' * 64), 1)
        self.assertFalse(path.exists())
        self.assertEqual(export(target, digest), 0)
        self.assertEqual(grade(self.root, target, expected, before), 'pass')
        path.write_text('owned')
        self.assertEqual(export(target, digest), 1)
        self.assertEqual(path.read_text(), 'owned')


if __name__ == '__main__':
    cli = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
