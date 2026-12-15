"""Exercise the real Git merge and push against local repositories. Fake only GitHub."""

import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import nexus_sync as sync
from nexus_sync import BASE, Manual, candidate, git, reconcile


def commit(path, text):
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    Path(path).write_text(text)
    git('add', path)
    git('commit', '-qm', 'fixture')
    return git('rev-parse', 'HEAD')


class Sync(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(tmp.name)
        git('init', '-q', '-b', 'main')
        git('config', 'user.name', 'Test')
        git('config', 'user.email', 'tests@example.org')
        git('init', '--bare', '-q', 'remote.git')
        git('remote', 'add', 'origin', str(Path('remote.git').resolve()))
        self.file = 'apps/cli/src/view.rs'
        self.lines = 'Nexus\n1\n2\n3\n4\n5\nold\n'
        self.base = commit(self.file, self.lines)
        git('switch', '-qc', 'upstream')
        self.tip = commit(self.file, self.lines.replace('old', 'new'))
        git('switch', '-q', 'main')
        commit(self.file, self.lines.replace('Nexus', 'Sluice'))
        self.main = commit(BASE, self.base + '\n')
        self.branch = sync.PREFIX + self.base

    def test_no_change_has_no_side_effects(self):
        with patch.object(sync, 'api') as api:
            reconcile(self.main, self.base, self.base, True)
            api.assert_not_called()
        self.assertEqual(git('ls-remote', 'origin'), '')

    def test_replay_and_disjoint_customization(self):
        head, paths = candidate(self.main, self.base, self.tip)
        self.assertEqual(paths, [self.file])
        self.assertEqual(git('show', f'{head}:{self.file}'), 'Sluice\n1\n2\n3\n4\n5\nnew')
        self.assertEqual(candidate(self.main, self.base, self.tip)[0], head)
        self.assertEqual(git('show', f'{head}:{BASE}'), self.tip)
        self.assertEqual(git('show', f'main:{BASE}'), self.base)
        self.assertEqual(git('status', '--short', '--untracked-files=no'), '')

    def test_conflict_and_sensitive_files(self):
        git('switch', '-q', 'upstream')
        clash = commit(self.file, self.lines.replace('Nexus', 'Other'))
        with self.assertRaisesRegex(Manual, 'conflict'):
            candidate(self.main, self.base, clash)
        for path in ['.github/workflows/cli.yml', 'apps/cli/src/permissions.rs', 'build.rs']:
            git('reset', '--hard', self.tip)
            with self.assertRaisesRegex(Manual, 'Sensitive'):
                candidate(self.main, self.base, commit(path, 'change'))

    def test_retry_after_push_and_frozen_batch(self):
        main = {'object': {'sha': self.main}}
        with patch.object(sync, 'api', side_effect=[[], main, [], OSError('offline')]):
            with self.assertRaises(OSError):
                reconcile(self.main, self.base, self.tip, True)
        remote = git('ls-remote', 'origin')
        self.assertIn(self.branch, remote)
        git('switch', '-q', 'upstream')
        later = commit('docs/later.md', 'defer')
        with patch.object(sync, 'api', side_effect=[[], main, [], {'html_url': 'PR'}]) as api:
            reconcile(self.main, self.base, later, True)
            self.assertEqual(api.call_args.kwargs['head'], self.branch)
        self.assertEqual(git('ls-remote', 'origin'), remote)
        self.assertEqual(git('show', f'main:{BASE}'), self.base)

    def test_merge_requires_current_review_and_complete_green_checks(self):
        head, _ = candidate(self.main, self.base, self.tip)
        git('push', '-q', 'origin', f'{head}:refs/heads/{self.branch}')
        main = {'object': {'sha': self.main}}
        pr = {'number': 7, 'state': 'open', 'draft': False, 'mergeable_state': 'clean',
              'user': {'login': sync.BOT}, 'comments': 0, 'review_comments': 0,
              'base': {'ref': 'main', 'sha': self.main},
              'head': {'ref': self.branch, 'sha': head, 'repo': {'full_name': sync.REPO}}}
        approval = {'user': {'login': 'raydocs'}, 'state': 'APPROVED', 'commit_id': head, 'body': 'Reviewed'}
        runs = [{'head_sha': head, 'app': {'id': 15368}, 'name': name, 'status': 'completed', 'conclusion': 'success'}
                for name in ['cli', 'leak-gate', 'verify']]
        for review, checks, pull in [([], runs, pr), ([approval | {'commit_id': self.base}], runs, pr),
                                     ([approval], runs[1:], pr), ([approval], runs + [runs[0] | {'conclusion': 'failure'}], pr),
                                     ([approval], runs, pr | {'user': {'login': 'someone'}}),
                                     ([approval], runs, pr | {'head': pr['head'] | {'sha': self.tip}}),
                                     ([approval], runs, pr | {'base': {'sha': self.tip, 'ref': 'main'}}),
                                     ([approval], runs, pr)]:
            responses = [[pr], main, review, {'total_count': len(checks), 'check_runs': checks},
                         {'total_count': 0, 'statuses': []}, pull,
                         {'total_count': 1, 'workflow_runs': [{'conclusion': 'success'}]}, main,
                         {'merged': True, 'sha': 'merged'}, {'object': {'sha': 'merged'}}, {}]
            with patch.object(sync, 'api', side_effect=responses) as api:
                if review == [approval] and checks == runs and pull == pr:
                    reconcile(self.main, self.base, self.tip, True)
                    self.assertEqual(api.call_args_list[8].kwargs['sha'], head)
                else:
                    with self.assertRaises(Manual):
                        reconcile(self.main, self.base, self.tip, True)
                    self.assertTrue(all(len(c.args) == 1 for c in api.call_args_list))


if __name__ == '__main__':
    unittest.main()
