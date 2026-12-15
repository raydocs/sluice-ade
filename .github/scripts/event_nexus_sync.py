"""Validate a queue delivery against live GitHub and claim at most one attempt per stage."""

import argparse
import re
import subprocess

from gates_nexus_sync import expected
from nexus_sync import BASE, BOT, PREFIX, QUEUE, REPO, UPSTREAM, Manual, api, candidate, git, trusted


def failed_runs(number, main, head, branch, paths):
    data = api(f'actions/runs?event=pull_request&head_sha={head}&per_page=100')
    runs = data['workflow_runs']
    if data['total_count'] != len(runs):
        raise Manual('Incomplete run list.')
    workflows = {path for path, _ in expected(paths, 'pull_request')}
    return [run['id'] for run in runs if run['path'] in workflows and run['event'] == 'pull_request'
            and run['head_sha'] == head and run['head_branch'] == branch and run['conclusion'] == 'failure'
            and any(p['number'] == number and p['head']['sha'] == head and p['base']['sha'] == main
                    and p['base']['ref'] == 'main' for p in run['pull_requests'])]


def validate(comment_id, stage):
    comment = api(f'issues/comments/{comment_id}')
    match = re.fullmatch(r'Nexus batch ([1-9][0-9]*) ([a-f0-9]{40}) ([a-f0-9]{40}) ([a-f0-9]{40})', comment['body'])
    if (not match or comment['user']['login'] != BOT or comment['created_at'] != comment['updated_at']
            or comment['issue_url'] != f'https://api.github.com/repos/{REPO}/{QUEUE}' or not api(QUEUE)['locked']):
        raise Manual('Untrusted queue record.')
    number, main, head, target = match.groups()
    number = int(number)
    if git('rev-parse', 'HEAD') != main or api('git/ref/heads/main')['object']['sha'] != main:
        raise Manual('Use a clean checkout of the current fork main. Discard stale events.')
    base = git('show', f'{main}:{BASE}')
    branch = PREFIX + base
    git('fetch', '--quiet', '--no-tags', '--no-recurse-submodules', UPSTREAM, 'refs/heads/main')
    if git('merge-base', target, 'FETCH_HEAD') != target:
        raise Manual('Target left upstream main.')
    rebuilt, paths = candidate(main, base, target)
    if rebuilt != head or not trusted(api(f'pulls/{number}'), main, head, branch):
        raise Manual('Candidate changed or cannot be reproduced.')
    failures = failed_runs(number, main, head, branch, paths) if stage == 'repair' else []
    if stage == 'repair' and not failures:
        raise Manual('No matching failed CI run.')
    return number, main, head, failures


def claim(comment_id, stage):
    # GitHub returns 201 for a new reaction and 200 if this account already reacted.
    reaction = {'review': 'eyes', 'repair': 'confused'}[stage]
    headers = subprocess.check_output(['gh', 'api', '-i', f'repos/{REPO}/issues/comments/{comment_id}/reactions',
                                       '-X', 'POST', '-f', f'content={reaction}'], text=True)
    if headers.splitlines()[0].split()[1] != '201':
        raise Manual('Duplicate or uncertain claim. Do not retry automatically.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('comment', type=int)
    parser.add_argument('stage', choices=['review', 'repair'])
    parser.add_argument('--claim', action='store_true')
    args = parser.parse_args()
    try:
        number, main, head, failures = validate(args.comment, args.stage)
        if args.claim:
            claim(args.comment, args.stage)
        print('Claimed' if args.claim else 'Preview', args.stage, number, main, head, failures)
    except Manual as error:
        parser.exit(1, str(error) + '\n')
