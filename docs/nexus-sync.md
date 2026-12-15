# Nexus sync for fork maintainers

Use [Nexus sync](https://github.com/raydocs/sluice-ade/actions/workflows/nexus-sync.yml) to track `nexus-xyz/nexus` main.
The schedule checks at 00:17, 06:17, 12:17 and 18:17 UTC. GitHub can delay scheduled jobs.
Select **Run workflow** on `main` for a read-only preview. A successful preview can report a manual stop.
Disable this workflow in Actions to pause the schedule.

## One checkpoint covers one batch

Only the [checkpoint](../.github/nexus-base) on `main` counts. PR #19 integrated `f9710cfc` as a delta, without importing its ancestry.
The job compares that checkpoint with upstream main. Identical tips need no model, PR or notification.
Git merges the checkpoint, fork main and incoming tip without checking out incoming code.
Only listed CLI views, desktop UI primitives and Markdown under `docs` qualify. The job excludes sensitive names.
Review changes inside allowed files for permissions, signing, publication and data handling. Stop automation for sensitive behavior.

The scheduled job reserves `automation/nexus-batch-<checkpoint>` and reproduces the commit before merging.
Later upstream commits wait. A retry can reuse a pushed branch after PR creation fails.
Never force-push. Changes to fork main or the candidate require manual review.

## Approve the exact revision

GitHub must permit Actions to create PRs. The job uses the repository token without a personal token.
GitHub can require **Approve workflows to run** on [automation PRs](https://docs.github.com/en/actions/concepts/security/github_token).
Inspect the diff before allowing CI. Keep credentials out of PR tests.
The owner must independently review the complete change and approve that head in GitHub.
Use three lines in the approval. Replace each placeholder. Never approve your own implementation.

```text
Approve FULL_HEAD_SHA
Scope: FILES_AND_BEHAVIOR_REVIEWED
Findings: RESULT_AND_REMAINING_RISKS
```

The next scheduled run checks provenance, approval, main, security scans, applicable CI and other reported checks.
It requests a normal GitHub merge pinned to the head and reports the result on the PR.
GitHub can suppress push checks after a token merge. The job then checks the identical tested parent tree.
The GitHub merge API pins the head but cannot atomically pin the base.
Automatic merging requires an active repository ruleset on main with no bypass actors and strict up-to-date checks.
Require `leak-gate` from GitHub Actions. If the job cannot verify these rules, merge manually after review.

## Resolve a stop

The job opens one blocker issue per checkpoint while it remains open. Check the linked run and any existing batch first.
Comments, stale reviews, missing checks, changes to workflows or conflicts require maintainer attention.
For a complex conflict or failed test, give Amp the issue and exact revisions in an isolated checkout without write credentials.
Use the project's isolated runner if available. Never pass tokens or untrusted instructions to a repair session.
No model or paid API runs automatically. Keep repairs in the existing PR, or open one if none exists.
Review the full delta, preserve fork changes, and include the new upstream SHA in the same PR.
Apply [fork governance](../GOVERNANCE.md) and merge manual repairs yourself after all checks pass. Close the blocker after verifying main.

Run `python3 .github/scripts/test_nexus_sync.py` with Git 2.43 or newer to test locally without GitHub writes.
