"""Evidence required before the scheduled job may request a GitHub merge."""

from fnmatch import fnmatchcase
import json
from pathlib import Path
import re

WORKFLOWS = Path(__file__).resolve().parents[1] / 'workflows'
ACTIONS = 15368


def protected(api):
    # Require GitHub itself to reject a stale base between our last read and PUT.
    for rule in api('rules/branches/main'):
        if rule['type'] != 'required_status_checks' or rule['ruleset_source_type'] != 'Repository':
            continue
        params = rule['parameters']
        if not params['strict_required_status_checks_policy'] or not any(
                c['context'] == 'leak-gate' and c.get('integration_id') == ACTIONS
                for c in params['required_status_checks']):
            continue
        ruleset = api(f'rulesets/{rule["ruleset_id"]}')
        if ruleset['enforcement'] == 'active' and ruleset.get('bypass_actors') == []:
            return True
    return False


def expected(paths, event):
    jobs = {'leak-gate': {'leak-gate'}}
    if event == 'pull_request':
        jobs['nexus-sync'] = {'verify'}
    # Read the fork's path filters, never YAML from the candidate checkout.
    for workflow, names in {
        'architecture': {'ratchet'}, 'cli': {'cli'}, 'crates': {'crates'},
        'desktop': {f'desktop ({system}-latest)' for system in ('ubuntu', 'windows', 'macos')},
        'mobile': {'checks', 'android-debug'},
    }.items():
        text = (WORKFLOWS / f'{workflow}.yml').read_text()
        match = re.search(rf'^  {event}:\n(?:    branches: \[main\]\n)?    paths: (\[.*\])$', text, re.M)
        if not match:
            raise ValueError(f'Review path filter for {workflow}')
        if any(fnmatchcase(path, pattern) for pattern in json.loads(match[1]) for path in paths):
            jobs[workflow] = names
    return {(f'.github/workflows/{workflow}.yml', job) for workflow, names in jobs.items() for job in names}


def green(api, runs, sha, paths, branch, number=None, base=None):
    event = 'pull_request' if number else 'push'
    suites = {}
    if len(runs['workflow_runs']) != runs['total_count']:
        return False
    for run in runs['workflow_runs']:
        if (run['head_sha'] != sha or run['event'] != event or run['head_branch'] != branch
                or run['conclusion'] != 'success'):
            return False
        if number and not any(p['number'] == number and p['base']['sha'] == base and p['base']['ref'] == 'main'
                              and p['head']['sha'] == sha for p in run['pull_requests']):
            return False
        suites[run['check_suite_id']] = run['path']
    checks = api(f'commits/{sha}/check-runs?per_page=100')
    statuses = api(f'commits/{sha}/status?per_page=100')
    if checks['total_count'] != len(checks['check_runs']) or statuses['total_count'] != len(statuses['statuses']):
        return False
    if any(s['state'] != 'success' for s in statuses['statuses']):
        return False
    passed = set()
    for check in checks['check_runs']:
        # Scheduled jobs (including this one) also attach checks to the current main commit.
        if event == 'push' and check['app']['id'] == ACTIONS and check['check_suite']['id'] not in suites:
            continue
        if check['head_sha'] != sha or check['status'] != 'completed':
            return False
        workflow = suites.get(check['check_suite']['id']) if check['app']['id'] == ACTIONS else None
        if check['conclusion'] == 'skipped' and (workflow, check['name']) in {
            ('.github/workflows/nexus-sync.yml', 'sync'), ('.github/workflows/mobile.yml', 'android-e2e')
        }:
            continue
        if check['conclusion'] != 'success':
            return False
        passed.add((workflow, check['name']))
    return expected(paths, event) <= passed


def verified(api, git, main, head, branch, number, paths):
    runs = api(f'actions/runs?event=pull_request&head_sha={head}&per_page=100')
    if not green(api, runs, head, paths, branch, number, main):
        return False
    runs = api(f'actions/runs?event=push&head_sha={main}&per_page=100')
    parents = git('show', '-s', '--format=%P', main).split()
    files = git('diff', '--no-renames', '--name-only', '-z', parents[0], main).split('\0')
    if runs['total_count']:
        return green(api, runs, main, files, 'main')
    # A token merge suppresses push workflows. Require the identical tested tree and merged PR.
    if len(parents) != 2 or git('rev-parse', main + '^{tree}') != git('rev-parse', parents[1] + '^{tree}'):
        return False
    previous = parents[1]
    pulls = [p for p in api(f'commits/{previous}/pulls') if p['merge_commit_sha'] == main and p['merged_at']
             and p['head']['sha'] == previous and p['base']['ref'] == 'main']
    if len(pulls) != 1:
        return False
    runs = api(f'actions/runs?event=pull_request&head_sha={previous}&per_page=100')
    return green(api, runs, previous, files, pulls[0]['head']['ref'], pulls[0]['number'], parents[0])
