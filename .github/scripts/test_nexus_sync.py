"""Exercise the real Git merge and push against local repositories. Fake only GitHub."""

import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import event_nexus_sync as event
import nexus_sync as sync
import recheck_nexus_sync as recheck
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
        self.file = 'apps/cli/src/tui/view.rs'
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
        for path in ['.github/workflows/cli.yml', 'apps/cli/src/permissions.rs', 'build.rs',
                     'crates/nexus-desktop-services/src/keychain.rs',
                     'crates/nexus-desktop-services/src/updates/install.rs']:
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
        head = remote.split()[0]
        pr = self.pull(head)
        queue = {'locked': True, 'state': 'open', 'comments': 0}
        with patch.object(sync, 'api', side_effect=[[], main, [], pr, queue, [], {}]) as api:
            reconcile(self.main, self.base, later, True)
            self.assertEqual(api.call_args_list[3].kwargs['head'], self.branch)
            self.assertEqual(api.call_args.args, ('issues/29/comments', 'POST'))
            body = api.call_args.kwargs['body']
            self.assertEqual(body, f'Nexus batch 7 {self.main} {head} {self.tip}')
        # A lost POST response must not open another PR or wake the reviewer twice.
        sent = {'user': {'login': sync.BOT}, 'body': body}
        with patch.object(sync, 'api', side_effect=[[pr], main, queue, [sent], [], pr]) as api:
            with self.assertRaisesRegex(Manual, 'Check PR'):
                reconcile(self.main, self.base, later, True)
            self.assertTrue(all(len(c.args) == 1 for c in api.call_args_list))
        self.assertEqual(git('ls-remote', 'origin'), remote)
        self.assertEqual(git('show', f'main:{BASE}'), self.base)

    def pull(self, head):
        return {'number': 7, 'state': 'open', 'draft': False, 'mergeable_state': 'clean', 'html_url': 'PR',
                'user': {'login': sync.BOT}, 'comments': 0, 'review_comments': 0,
                'base': {'ref': 'main', 'sha': self.main},
                'head': {'ref': self.branch, 'sha': head, 'repo': {'full_name': sync.REPO}}}

    def test_claim_only_a_reproduced_live_batch_and_matching_failure(self):
        head, _ = candidate(self.main, self.base, self.tip)
        git('push', '-q', 'origin', 'upstream:main')
        pr = self.pull(head)
        comment = {'body': f'Nexus batch 7 {self.main} {head} {self.tip}', 'user': {'login': sync.BOT},
                   'created_at': 'now', 'updated_at': 'now',
                   'issue_url': 'https://api.github.com/repos/raydocs/sluice-ade/issues/29'}
        failure = {'id': 42, 'event': 'pull_request', 'path': '.github/workflows/cli.yml',
                   'head_branch': self.branch, 'head_sha': head, 'conclusion': 'failure', 'pull_requests': [pr]}
        responses = [comment, {'locked': True, 'state': 'open'}, {'object': {'sha': self.main}}, pr]
        with patch.object(event, 'UPSTREAM', 'origin'):
            for stage in ('review', 'repair'):
                with patch.object(event, 'api', side_effect=[comment, {'locked': True, 'state': 'closed'}]), self.assertRaises(Manual):
                    event.validate(5, stage)
            with patch.object(event, 'api', side_effect=responses):
                self.assertEqual(event.validate(5, 'review'), (7, self.main, head, []))
            for bad in [comment | {'updated_at': 'later'}, comment | {'user': {'login': 'outsider'}},
                        comment | {'body': comment['body'].replace(head, self.tip)}]:
                with patch.object(event, 'api', side_effect=[bad, *responses[1:]]), self.assertRaises(Manual):
                    event.validate(5, 'review')
            for run in [failure, failure | {'head_sha': self.tip}, failure | {'event': 'push'},
                        failure | {'conclusion': 'success'}, failure | {'pull_requests': []}]:
                with patch.object(event, 'api', side_effect=[*responses, {'total_count': 1, 'workflow_runs': [run]}]):
                    if run == failure:
                        self.assertEqual(event.validate(5, 'repair')[-1], [42])
                    else:
                        with self.assertRaises(Manual):
                            event.validate(5, 'repair')
            newer = failure | {'id': 43, 'conclusion': 'success'}
            with patch.object(event, 'api', side_effect=[*responses, {'total_count': 2, 'workflow_runs': [newer, failure]}]), self.assertRaises(Manual):
                event.validate(5, 'repair')
            for id_, code in [(5, 201), (8, 200)]:
                with patch.object(event, 'api', side_effect=[*responses, {'total_count': 1, 'workflow_runs': [failure]}]):
                    number, *_ = event.validate(id_, 'repair')
                with patch('subprocess.check_output', side_effect=['139067258', f'HTTP/2.0 {code}']) as gh:
                    if code == 201:
                        event.claim(number, 'repair')
                    else:
                        with self.assertRaisesRegex(Manual, 'Duplicate'):
                            event.claim(number, 'repair')
                    self.assertIn('repos/raydocs/sluice-ade/issues/7/reactions', gh.call_args.args[0])
        with patch('subprocess.check_output', return_value='123'), self.assertRaises(Manual):
            event.claim(7, 'review')

    def test_patch_never_changes_checkout_or_crosses_batch(self):
        head, _ = candidate(self.main, self.base, self.tip)
        fix = git('diff', head, self.main, '--', self.file) + '\n'
        with patch.object(recheck, 'isolated', side_effect=[1, 0]) as run:
            tree = recheck.recheck(head, fix, ['check'])
            self.assertEqual(git('show', f'{tree}:{self.file}'), git('show', f'main:{self.file}'))
            self.assertEqual([call.args[0] for call in run.call_args_list], [head, tree])
        with patch.object(recheck, 'isolated', side_effect=[1, 1]), self.assertRaisesRegex(Manual, 'after repair'):
            recheck.recheck(head, fix, ['check'])
        with self.assertRaisesRegex(Manual, 'Sensitive'):
            recheck.recheck(head, git('diff', head, self.main, '--', BASE) + '\n', ['check'])
        self.assertEqual(git('status', '--short', '--untracked-files=no'), '')

    @patch.object(sync, 'enqueue', return_value=None)
    def test_merge_requires_current_review_and_complete_green_checks(self, enqueue):
        head, _ = candidate(self.main, self.base, self.tip)
        git('push', '-q', 'origin', f'{head}:refs/heads/{self.branch}')
        main = {'object': {'sha': self.main}}
        pr = self.pull(head)
        approval = {'user': {'login': 'raydocs'}, 'state': 'APPROVED', 'commit_id': head,
                    'body': f'Approve {head}\nScope: view\nFindings: No blockers'}
        runs = [{'head_sha': head, 'app': {'id': 15368}, 'name': name, 'status': 'completed',
                 'conclusion': 'success', 'check_suite': {'id': i}}
                for i, name in enumerate(['cli', 'leak-gate', 'verify'])]
        workflows = [{'head_sha': head, 'event': 'pull_request', 'head_branch': self.branch,
                      'check_suite_id': i, 'path': f'.github/workflows/{name}.yml',
                      'pull_requests': [pr], 'conclusion': 'success'}
                     for i, name in enumerate(['cli', 'leak-gate', 'nexus-sync'])]
        push = {'total_count': 1, 'workflow_runs': [{'event': 'push', 'head_branch': 'main',
                'head_sha': self.main, 'conclusion': 'success', 'check_suite_id': 1,
                'path': '.github/workflows/leak-gate.yml'}]}
        status = {'total_count': 0, 'statuses': []}
        main_checks = {'total_count': 1, 'check_runs': [runs[1] | {'head_sha': self.main}]}
        rules = [{'type': 'required_status_checks', 'ruleset_source_type': 'Repository', 'ruleset_id': 1,
                  'parameters': {'strict_required_status_checks_policy': True,
                                 'required_status_checks': [{'context': 'leak-gate', 'integration_id': 15368}]}}]
        for review, checks, pull in [([], runs, pr), ([approval | {'commit_id': self.base}], runs, pr),
                                     ([approval | {'body': 'Reviewed'}], runs, pr),
                                     ([approval], [runs[0] | {'check_suite': {'id': 1}}, *runs[1:]], pr),
                                     ([approval], runs[1:], pr), ([approval], runs + [runs[0] | {'conclusion': 'failure'}], pr),
                                     ([approval], runs, pr | {'user': {'login': 'someone'}}),
                                     ([approval], runs, pr | {'head': pr['head'] | {'sha': self.tip}}),
                                     ([approval], runs, pr | {'base': {'sha': self.tip, 'ref': 'main'}}),
                                     ([approval], runs, pr)]:
            responses = [[pr], main, review, pull, {'total_count': 3, 'workflow_runs': workflows},
                         {'total_count': len(checks), 'check_runs': checks}, status, push, main_checks, status,
                         rules, {'bypass_actors': [], 'enforcement': 'active'}, main,
                         {'merged': True, 'sha': 'merged'}, {'object': {'sha': 'merged'}}, {}]
            with patch.object(sync, 'api', side_effect=responses) as api:
                if review == [approval] and checks == runs and pull == pr:
                    reconcile(self.main, self.base, self.tip, True)
                    self.assertEqual(api.call_args_list[-3].kwargs['sha'], head)
                else:
                    with self.assertRaises(Manual):
                        reconcile(self.main, self.base, self.tip, True)
                    self.assertTrue(all(len(c.args) == 1 for c in api.call_args_list))

        for index, replacement in [(10, []), (11, {'enforcement': 'active', 'bypass_actors': ['someone']}),
                                   (12, {'object': {'sha': 'moved'}}), (8, {'total_count': 1, 'check_runs': []})]:
            blocked = responses.copy()
            blocked[index] = replacement
            with patch.object(sync, 'api', side_effect=blocked) as api:
                with self.assertRaises(Manual):
                    reconcile(self.main, self.base, self.tip, True)
                self.assertTrue(all(len(c.args) == 1 for c in api.call_args_list))

        from gates_nexus_sync import green
        with patch.object(sync, 'api', side_effect=[main_checks, status]):
            self.assertFalse(green(sync.api, push, self.main, ['crates/example/src/lib.rs'], 'main'))


if __name__ == '__main__':
    unittest.main()
