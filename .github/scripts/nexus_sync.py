"""Reconcile one immutable Nexus batch. Never check out or execute the incoming tree."""

import json
import os
import re
import subprocess
import sys
import tempfile

from gates_nexus_sync import protected, verified

REPO = 'raydocs/sluice-ade'
UPSTREAM = 'https://github.com/nexus-xyz/nexus.git'
BASE = '.github/nexus-base'
BOT = 'github-actions[bot]'
PREFIX = 'automation/nexus-batch-'
QUEUE = 'issues/29'
SHA = re.compile('[0-9a-f]{40}')


class Manual(Exception):
    """Stop before publishing an ambiguous change."""


def git(*args, data=None, **settings):
    env = {k: v for k, v in os.environ.items() if k not in ('GH_TOKEN', 'GITHUB_TOKEN')}
    return subprocess.check_output(['git', *args], input=data, text=True, env=env | settings).rstrip('\n')


def api(path, method='GET', **fields):
    return json.loads(subprocess.check_output(
        ['gh', 'api', f'repos/{REPO}/{path}', '-X', method, '--input', '-'],
        input=json.dumps(fields) if fields else '', text=True))


def changes(start, end):
    raw = git('diff', '--no-renames', '--raw', '-z', start, end).split('\0')
    paths = []
    for meta, path in zip(raw[::2], raw[1::2]):
        modes = meta[1:].split()[:2]
        if (not set(modes) <= {'100644', '000000'}
                or not re.fullmatch(r'apps/cli/src/tui/(view|list|markdown)\.rs|'
                                    r'crates/nexus-desktop-ui/src/(badge|bounds|buttons|format|motion|palette|tokens)\.rs|'
                                    r'docs/[\w/-]+\.md', path)
                or re.search('auth|privileg|permission|sign|release|deploy|secret|sandbox|policy|credential|token|security|gateway|cloud|debug_driver', path, re.I)):
            raise Manual('Sensitive or unsupported paths require maintainer review.')
        paths.append(path)
    if len(paths) > 250:
        raise Manual('Split this batch before the GitHub path filter limit.')
    return paths


def candidate(main, base, target):
    if target == base or not SHA.fullmatch(target) or not SHA.fullmatch(base) or git('merge-base', base, target) != base:
        raise Manual('The checkpoint is not an ancestor of the proposed upstream revision.')
    changes(base, target)
    try:
        tree = git('merge-tree', '--write-tree', f'--merge-base={base}', main, target)
    except subprocess.CalledProcessError as error:
        if error.returncode != 1:
            raise
        raise Manual('Three-way conflict. Preserve Sluice changes and resolve in isolation.') from error
    paths = changes(main, tree)
    with tempfile.TemporaryDirectory() as folder:
        index = {'GIT_INDEX_FILE': f'{folder}/index'}
        git('read-tree', tree, **index)
        blob = git('hash-object', '-w', '--stdin', data=target + '\n')
        git('update-index', '--add', '--cacheinfo', f'100644,{blob},{BASE}', **index)
        tree = git('write-tree', **index)
    # Rebuild the exact commit on each run. Branch names and PR descriptions are not provenance.
    date = git('show', '-s', '--format=%cI', main)
    identity = {f'GIT_{role}_{field}': value for role in ('AUTHOR', 'COMMITTER')
                for field, value in [('NAME', BOT), ('EMAIL', '41898282+github-actions[bot]@users.noreply.github.com'), ('DATE', date)]}
    head = git('commit-tree', tree, '-p', main, '-m', f'Integrate Nexus {base}..{target}', **identity)
    return head, paths


def trusted(pr, main, head, branch):
    return (pr['user']['login'] == BOT and pr['head']['repo']['full_name'] == REPO
            and pr['head']['ref'] == branch and pr['head']['sha'] == head
            and pr['base']['ref'] == 'main' and pr['base']['sha'] == main
            and pr['state'] == 'open' and not pr['draft'])


def enqueue(pr, main, head, branch, target):
    if not trusted(pr, main, head, branch):
        raise Manual('Cannot route an untrusted candidate.')
    queue = api(QUEUE)
    if not queue['locked'] or queue['state'] != 'open':
        raise Manual('The review queue must be open and locked.')
    body = f'Nexus batch {pr["number"]} {main} {head} {target}'
    for page in range(1, queue['comments'] // 100 + 2):
        comments = api(f'{QUEUE}/comments?per_page=100&page={page}')
        if any(c['user']['login'] == BOT and c['body'] == body for c in comments):
            return
        if len(comments) < 100:
            api(f'{QUEUE}/comments', 'POST', body=body)
            return
    raise Manual('Review queue changed. Check for an existing delivery.')


def ready(pr, main, head, branch, reviews):
    if (not trusted(pr, main, head, branch) or pr['mergeable_state'] != 'clean'
            or pr['review_comments'] or pr['comments'] or len(reviews) >= 100):
        return False
    return bool(reviews) and all(
        r['user']['login'] == 'raydocs' and r['state'] == 'APPROVED' and r['commit_id'] == head
        and re.fullmatch(rf'Approve {head}\nScope: \S[^\n]*\nFindings: \S.*',
                         (r['body'] or '').replace('\r', '').strip(), re.S) for r in reviews)


def reconcile(main, base, tip, apply):
    if base == tip:
        print('Up to date.')
        return
    branch = PREFIX + base
    target = tip
    if apply:
        pulls = api('pulls?state=open&per_page=100')
        batches = [p for p in pulls if p['head']['ref'].startswith(PREFIX)]
        if len(pulls) >= 100 or len(batches) > 1 or (batches and batches[0]['head']['ref'] != branch):
            raise Manual('Inspect outstanding sync PRs before opening another.')
        # Keep the reviewed batch stable. Later upstream commits wait for the next baseline.
        remote = git('ls-remote', 'origin', f'refs/heads/{branch}')
        if remote:
            old = remote.split()[0]
            target = git('show', f'{old}:{BASE}')
            if not SHA.fullmatch(target) or git('merge-base', target, tip) != target:
                raise Manual('Batch target left upstream main.')
        elif batches:
            raise Manual('Missing sync branch.')
    head, paths = candidate(main, base, target)
    print(f'Nexus {base}..{target}: {len(paths)} changed paths, candidate {head}.')
    if not apply:
        return
    if api('git/ref/heads/main')['object']['sha'] != main:
        raise Manual('Main moved. Recheck before proceeding.')
    if remote and old != head:
        raise Manual('Main or the candidate changed. Review manually. Never overwrite it.')
    if not batches:
        if api(f'pulls?state=closed&head=raydocs:{branch}'):
            raise Manual('A maintainer closed this batch. Do not reopen automatically.')
        if not remote:
            subprocess.run(['git', '-c', 'credential.helper=!gh auth git-credential', 'push', 'origin',
                            f'{head}:refs/heads/{branch}'], check=True)
        created = api('pulls', 'POST', head=branch, base='main', title=f'Sync Nexus through {target[:12]}',
                      body=f'Compare https://github.com/nexus-xyz/nexus/compare/{base}...{target}.\n\n'
                           f'Approve CI runs if prompted. Review `{head}` against `{main}` before approving. '
                           'Independent review queue: #29. See docs/nexus-sync.md for approval requirements. '
                           'No deployment or release. No new agent interface or CI job.')
        print(created['html_url'])
        enqueue(created, main, head, branch, target)
        return
    number = batches[0]['number']
    endpoint = f'pulls/{number}'
    enqueue(batches[0], main, head, branch, target)
    reviews = api(f'{endpoint}/reviews?per_page=100')
    if not ready(api(endpoint), main, head, branch, reviews):
        raise Manual(f'Check PR #{number}: CI, review or provenance is incomplete. Do not merge automatically.')
    if not verified(api, git, main, head, branch, number, paths):
        raise Manual(f'Incomplete or failing CI for PR #{number} or main.')
    if not protected(api):
        raise Manual('Strict main rules without bypass are required for automatic merging.')
    if api('git/ref/heads/main')['object']['sha'] != main:
        raise Manual('Main moved during review.')
    result = api(f'{endpoint}/merge', 'PUT', sha=head, merge_method='merge',
                 commit_title=f'Sync Nexus through {target} (#{number})', commit_message=f'Link: {endpoint}')
    if not result['merged'] or api('git/ref/heads/main')['object']['sha'] != result['sha']:
        raise Manual('Verify the merge result on main.')
    api(f'issues/{number}/comments', 'POST', body=f'Integrated `{target}` into main at `{result["sha"]}`. No release.')


def run(apply):
    main = git('rev-parse', 'HEAD')
    base = git('show', f'{main}:{BASE}')
    if not SHA.fullmatch(base):
        raise Manual('Invalid Nexus baseline.')
    tip = 'main'
    try:
        tip = git('ls-remote', '--exit-code', UPSTREAM, 'refs/heads/main').split()[0]
        if base != tip:
            git('fetch', '--quiet', '--no-tags', '--no-recurse-submodules', UPSTREAM, 'refs/heads/main')
            tip = git('rev-parse', 'FETCH_HEAD')
        reconcile(main, base, tip, apply)
    except (Manual, subprocess.CalledProcessError) as error:
        reason = str(error) if isinstance(error, Manual) else 'Git or GitHub failed. Check permissions and the run log.'
        print(f'Manual review: {reason} Base {base}, upstream {tip}.')
        if apply:
            title = f'Nexus sync needs review from {base[:12]}'
            issues = api('issues?state=open&creator=github-actions%5Bbot%5D&per_page=100')
            if len(issues) < 100 and not any(i['title'] == title and 'pull_request' not in i for i in issues):
                api('issues', 'POST', title=title, body=f'@raydocs {reason}\n\n'
                    f'https://github.com/nexus-xyz/nexus/compare/{base}...{tip}\n\n'
                    f'https://github.com/{REPO}/actions/runs/{os.environ["GITHUB_RUN_ID"]}\n\n'
                    'Follow docs/nexus-sync.md. Run isolated CI before advancing the baseline.')
        if not isinstance(error, Manual):
            raise


if __name__ == '__main__':
    apply = sys.argv[1:] == ['--apply']
    if apply and (os.getenv('GITHUB_EVENT_NAME') != 'schedule' or os.getenv('GITHUB_REPOSITORY') != REPO
                  or os.getenv('GITHUB_REF') != 'refs/heads/main' or os.getenv('GITHUB_SHA') != git('rev-parse', 'HEAD')):
        sys.exit('Only scheduled runs on Sluice ADE main can write.')
    run(apply)
