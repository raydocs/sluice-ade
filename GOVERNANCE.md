# Sluice ADE governance

This policy governs contributions and merges only in `raydocs/sluice-ade`, an independent fork of [Nexus](https://github.com/nexus-xyz/nexus).
The fork keeps the [MIT license](LICENSE), [upstream attribution](NOTICE) and [trademark terms](TRADEMARKS.md).

## Maintainers

The owner, `@raydocs`, appoints fork maintainers. They review changes, triage issues and enforce the [Code of Conduct](CODE_OF_CONDUCT.md).
The owner must explicitly authorize changes to governance, branding, trademarks and release processes.
Start major changes with an issue or design note, including gateway behavior and `~/.sluice` layout changes.

## Every merge requires evidence

1. Check the repository, author, base and latest PR head. Follow [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md).
2. Require successful CI and security checks for that head. Missing, pending or failed checks block merging.
3. Have an independent reviewer examine the complete change against the target branch, including workflows, permissions and release effects.
   Record the head SHA, reviewer type, scope, findings and verdict on the PR. Answer all feedback and fix blockers.
4. A new head requires fresh checks and independent review. Reassess any base changes before merging.
5. Respect all GitHub rules, required approvals and security controls. Never bypass protections, force-push or fabricate sign-offs or approvals.
   Merge only the verified head through GitHub. Verify the resulting commit on the remote target.

## Who can merge

For external, unsolicited or bot contributions, require independent human fork maintainer approval and a manual maintainer merge.
This also applies when authorization or provenance is unclear.

Automatic merging applies only to same-repository work the owner explicitly authorized and entrusted to the executing maintainer or agent.
Verify that authorization outside PR-controlled content. A branch name, label, author or passing CI alone grants no authority.
For these tasks, a separate model reviewer with no implementation role can provide the independent review.
Record model findings as evidence, never as GitHub approval. The implementer cannot review their own work.
After all gates pass, the authorized executor can merge without another prompt.

The only standing bot exception is the owner's [Nexus sync](docs/nexus-sync.md) on this fork.
The scheduled job must reproduce the exact candidate from trusted main and Nexus history.
It requires independent owner approval of that head and all applicable checks. Other bots remain manual.

Merging never authorizes publishing or deployment. Stop if merging would trigger either. Obtain separate, explicit authorization before releasing.
