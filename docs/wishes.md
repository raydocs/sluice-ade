# Sluice wishes

Use `sluice wish` in a terminal to compare documents locally or request changes in a trusted project.
Build the CLI with `cargo build --locked -p nexus-cli`.
Run `target/debug/sluice wish` from the repository root.
Desktop needs a matching `sluice` CLI in addition to Codex. Run this from the matching source checkout:

```sh
cargo install --locked --path apps/cli --root ~/.local --bin sluice
```

Desktop checks absolute PATH entries and standard locations including `~/.local/bin` and `~/.cargo/bin`.
Use `codex login` with ChatGPT. Choose Use existing subscriptions, then Sluice Wish.
Without a project, choose a trusted local folder in the picker. Wish opens in that folder.
Press Ctrl+K or Cmd+K to find Sluice Wish or Switch connection. Remote and shared sessions cannot launch Wish.
The local workspace skips setup after you choose a CLI subscription. Advanced setup configures keys and custom model servers.
Paste one screenshot up to 5 MiB and type your goal. Press Enter. Send refinements while the writer works.
Compare the reference and latest review image. Select Show details for the checks. Stop cancels the active wave.
Keep editing your unsent draft while sending pauses. Desktop keeps its screenshot in memory until you close Wish.
If a request loses confirmation while you type, select Switch drafts to inspect both drafts before discarding either.
Check the queue before sending again. An unconfirmed request might already have started.
The previous comparison shows an earlier wave. It does not verify the current files or supply the next reference.
Check processes and edits before selecting Acknowledge without retry. Review waiting items before sending the draft.
Desktop accepts plain requests and `/new`. The local `sluice wish --stdio` process owns the project queue and checkpoint.
After a disconnect, select Show local diff to inspect tracked edits since HEAD, including unrelated changes.
Check untracked files separately. Select Reconnect without resending to read the checkpoint and independent check status.
Check running processes before acknowledging an interrupted write. Acknowledging never retries that write.
If the writer finished, enter the expected result in the reviewer field and select Continue review only.
This runs `/verify` with your subscription. It sends neither your draft nor images. Skipping review leaves the result unverified.
Remove the next waiting item or continue its saved text once. Each remaining item needs a separate choice.
During execution, select Save next queued text locally before sending a self-contained request to retain it across restarts.
This saves eligible text in the local checkpoint without enabling Codex history. Never include secrets. Filters can miss them.
Desktop omits attachments, reference-dependent requests and unsaved text. Re-enter omitted requests with their context.

Wish uses the Codex ChatGPT login independently of the chat gateway and agent payment settings.
The embedded Sluice bridge needs both configured origins and a free default listener. Otherwise check your standalone bridge or custom gateway.

## Use the terminal queue

Enter queues a request without interrupting the current wave.
Use `/next 2` to move waiting wish #2 first or `/drop 2` to remove it.
Numbers stay fixed. Keep attachments, task resets and their follow-ups in order.
In coding mode, ask `/btw What is a worktree?` without waiting for the current wave.
Only that question goes to ChatGPT in a separate temporary directory. Esc closes the answer. `/btw` reopens it.
Use `/plans` to check all four logins without sending a wish. This does not test model access.
Esc stops the current wave. Ctrl+D exits when idle.
Existing chat and agent commands keep their own routing and tools.

## Refine one task with screenshots

Describe the goal, then send refinements in the same coding composer. Paste a screenshot with Ctrl+V and describe the change.
Send “a little tighter” to use the same reference. A new image set replaces the old one.
Each visual result in the composer identifies the wave that supplied the reference images.
Enter `/new` alone before changing tasks. This clears the brief and images without reverting edits or deleting Codex history.

Wish keeps the first eligible goal and three recent refinements in memory, capped at 512 and 256 characters respectively.
Restate important constraints after longer exchanges. Plain requests reuse the current reference until you clear or replace it.
Wish checks the ChatGPT profile and the selected model's image support before sending images.
It checks the reported user, workspace name and plan. Avoid switching accounts during execution.
Visual waves use temporary Codex sessions. They offer Code Mode for related reads when available and otherwise use direct tools.
No mode selection or additional model is required.

The writer and reviewer receive the reference and a fresh tracked diff summary. They inspect relevant changes in the checkout.
For UI edits, the writer should render the changed view without sensitive data.
Wish sends a valid new render to the same provider for independent comparison alongside the reference.
Without that render, Wish labels the visual result unverified. Passing tests alone cannot establish a visual match.
Wish compares Git checkpoints before and after review. A checkpoint cannot detect temporary changes between scans.

The checkpoint records that a reference is required, without saving its contents. Reattach it and restate the goal after restarting.
Do the same after cancellation or failure. Check `/status` first. A text-only `/verify` cannot restore the image.
PDF and other document sessions still stay offline by default. Reopen Wish to return to coding.

## Batch related tools for one coding wave

Enter `/batch Find the retry policy, fix its limit and run its tests` in the Wish composer.
From a trusted checkout, run `sluice wish '/batch Find the retry policy, fix its limit and run its tests'`.
Omit `/batch` for small edits. Extra tool descriptions cost context even if the model only makes direct calls.
With native history off, requests such as “find all callers” can select Code Mode for the writer.
Simple file searches can use one direct command without loading extra tool descriptions.
Automatic selection keeps the reviewer on direct tools to avoid sending extra tool descriptions twice.
Explicit `/batch` requests Code Mode for both roles. Neither setting proves that Codex used a cell.
If the feature check fails, automatic selection reports the fallback and uses direct tools. Explicit `/batch` stops instead.
Use plain text with images. Keep documents, consultations and `/swarm` separate from `/batch`.

Use a ChatGPT login and an official Codex CLI with experimental Code Mode and its separate host.
Wish checks local feature support first. It requests the standalone host and disables the in-process fallback.
Codex can still choose direct tools. A model support warning means the model does not advertise Code Mode.
The model can combine searches, filter matches, read selected files and extract test results in one isolated cell.
Use `store` and `load` inside that turn for unchanged results. The independent reviewer gets a separate read-only process.
Codex checks nested tools under the same permissions as direct calls. Noninteractive approval requests fail closed.
Wish checks test command events and exit codes, not a cell's summary alone.

After the wave, enter `/evidence` in the same composer. Enter `/evidence 2` or `/evidence 2 3` for page three.
Output can contain sensitive text. Wish keeps the latest 16 command receipts in memory until the next wave or exit.
Direct coding commands also produce receipts. In Desktop, open Show details and select a receipt or Last page.
Each holds up to 512 command characters and 64 KiB of Codex output. Codex can truncate output earlier.
For larger output, Wish keeps the first 48 KiB and final 16 KiB. Pages contain up to 2,048 characters.
One-shot commands exit immediately. Neither `/persist on` nor session recovery saves these receipts.

Code Mode and experimental reports have a 16 MiB event budget per execution. The coding deadline is 30 minutes.
The initial tools use a 2,048-token output setting. This does not limit the total model spend.
After a conclusive review failure, one direct repair reuses the writer's report and review evidence. A fresh reviewer checks it.
If the writer stops with an uncertain outcome, inspect `/status` and your files before resolving it.
If only review stopped, use `/verify`. Wish never resumes a cell or replays an uncertain writer automatically.

## Recover a local coding session

Open Sluice Wish in the same folder. From elsewhere, run `sluice wish --sessions` and `sluice wish --resume ID`.
Use `/status` to check the folder, wave, last checkpoint and waiting numbers. Opening a session starts no inference.
Use one terminal per checkout. A second coding session cannot take the lock in the same CLI profile.

By default, Wish saves queue numbers, order and progress without request text.
Enter `/persist on` to save eligible waiting requests and allow official Codex history.
This setting applies to the current checkout. Never paste credentials. Detection cannot recognize every secret.
Wish saves eligible one-line waiting requests as local plaintext, up to 4,096 bytes each.
It omits suspected credentials, commands, attachments and offline follow-ups. Use `/drop N` and re-enter omitted requests.
Wish removes a waiting request from disk before starting it. The checkpoint never includes model replies or test output.

For persistent read-only questions, enter `/chat Remember blue` and reopen Wish in the same folder.
Enter `/chat Which color?` to continue by the saved chat ID. Prefix every question with `/chat`.
Each question starts one Codex turn in a temporary directory without a writer, reviewer, shell or web search.
Use short plain text without attachments. Chat and coding use separate IDs. Ordinary text still requests coding.

If `/status` says `Writer completed`, enter `/verify expected result` directly. This starts only a new independent review.
Wish pauses the queue if review cannot start, fails after repairs, or loses its result.
A guard can exit before Codex reports any events. Wish then reports `review start unconfirmed`.
Check usage before retrying. `/resolve N` releases the pause without marking the changes verified.

After an interruption, inspect the working tree, running processes and subscription usage.
Wish cannot determine whether a provider charged for an interrupted request.
If edits changed the saved workspace, inspect them before continuing waiting work.
Select Accept inspected edits or copy the exact `/accept` command from `/status` after resolving the interruption.
This updates the checkpoint without starting a writer or approving the result.
Use these commands in order as needed:

1. Enter `/resolve 3` for unknown wave 3 after checking its effects. This acknowledges the interruption without replaying it.
2. Enter `/verify expected result` for a new read-only review and test without another writer.
3. Enter `/continue new request` to send new instructions to the saved Codex writer by ID.
4. Check `/next N` and `/drop N` before `/resume`. The composer runs waiting requests in order.

Each review, continuation or resumed task can consume subscription quota. The one-shot `sluice wish /resume` starts one waiting request.
Wish never uses the most recent global Codex session. Only the initial eligible writer reports a reusable ID.
Ordinary requests start fresh writers. Reviews, repairs, swarm workers, attachments and side questions use temporary Codex sessions.
Codex manages its own history. `/persist off` forgets both references without deleting Codex history. Empty the queue first.

Checkpoints live under `agent-sessions/wishes` beside CLI configuration. Managed cache restrictions disable them. Analysis stays temporary.
With caching disabled, the coding composer still pauses uncertain work. Use `/status`, `/resolve N` and `/resume` before closing it.
Closing the composer discards this queue. You cannot enable `/persist` in this mode.
Git checkpoints require a commit. They digest tracked changes, status and nonignored untracked files, including files in new directories.
Wish hashes symbolic link targets without following them. It saves no file contents in the checkpoint.
An incomplete scan blocks verification and queued recovery. Check unreadable files and the 256 MiB total untracked file limit.
Keep the original checkout. A digest detects changes but cannot restore lost files or reverse external operations.

## Reuse one project decision in a new session

In a trusted Git checkout, use `/memory` to see local topics and current versions.
Save only decisions you approve. Include a reproducible experiment, commit or source in the evidence.
Never paste secrets. Shell history and terminal scrollback can retain commands.

```text
/memory save build Compare release builds | bench-A, commit abc123
/memory history build
/memory save build@1 Compare warm release builds | bench-B, commit def456
/use build@2 Check the benchmark script and test it
/memory retire build@2 The benchmark changed
/memory forget build@3
```

Use the versions your project returns. Each change advances the project counter.
A correction replaces the active decision. History retains old versions until you forget the topic.
Missing, stale or retired references stop before a model call.
The CLI does not verify evidence or expire decisions by date.

Automatic memory starts off. `/use` sends one current decision and its evidence to both roles for one coding wave.
The decision and evidence share 512 UTF-8 bytes. The formatted context has a 768-byte limit.
These commands do not accept attachments or run in offline document mode or analysis mode.

Wish stores decisions separately from shared notes in the local memory directory.
Its key combines the repository identity and main checkout path. Linked worktrees share decisions. Separate clones do not.
Moving the checkout or changing its origin can hide decisions. Forget them before reusing a checkout path.
Shared memory settings and exports do not include these records.

### Resume a project without a version number

Run `/memory on` once in a trusted clone. This allows Wish to send matching context to ChatGPT.
Type `继续上次的项目` to resume a single active topic. With several topics, name one or use `/use TOPIC@N request`.
Use `优化性能` to match a topic named `性能` or `performance`.
Run `/memory off` to stop automatic recall and new observations. Existing records and manual commands remain available.

Only ordinary single-worker coding requests without attachments use automatic memory.
Wish matches topic names and twelve categories in either English or Chinese.
It also checks the current decision for two distinct matching terms, including Chinese character pairs.
This local comparison ignores evidence, earlier versions and model choices. It cannot infer unrelated synonyms.
Wish skips conflicting matches. Unknown categories need a manually saved topic.
Run `cargo test --locked -p nexus-cli recall_across_models_and_revisions -- --nocapture` to inspect synthetic turns and context bytes.
The writer receives the decision and prior test runner within 640 UTF-8 bytes.
The reviewer receives evidence, prior failures and review guidance within 768 bytes.
Wish skips oversized context rather than splitting a decision. A repair repeats the context once.

After a passing review with test evidence, Wish records up to eight recent checks per revision.
For a new category it saves a recommendation to repeat the successful check.
Use `/memory history rounding` to inspect the runner, base commit when available, time and pre-repair failure class.
The base commit does not identify uncommitted edits. Reviewer technique labels remain hypotheses.
The ledger excludes automatic transcripts, command arguments and test output. It never replaces a manual decision during review.

## Compare a screenshot with a PDF offline

Install Poppler utilities and Tesseract with English and Simplified Chinese data.
On Debian, run `sudo apt install poppler-utils tesseract-ocr tesseract-ocr-chi-sim`.
Paste each file path separately into the composer. Check for both `[PDF #1]` and `[Image #2]` before pressing Enter.
Use Ctrl+V for a clipboard image. For a single request, run:

```sh
target/debug/sluice wish --file contract.pdf --file quote.png 'Compare the quote with the contract. Cite the pages.'
```

A PDF or UTF-8 TXT, MD or CSV file keeps the default session offline, including follow-ups.
Reopen the composer to code. Ask about a field by name to filter the cached evidence.
Use `/find renewal` to see up to 20 matching lines. The reader treats CSV as text.
A new document replaces the attachment set. A new screenshot alone replaces the screenshots for the same documents.
Reattach documents after a failure or cancellation.
The tools read temporary copies. No model, shell command from the documents, external search, repository edit or PR runs.

The comparison reads `Label: value`, `Label：value` and `Label = value` lines, not arbitrary prose or charts.
It ignores spaces and case in labels. Values must match exactly after trimming.
It checks the first 100 fields per screenshot and 100 physical pages per PDF (32 MiB maximum per PDF).
It uses OCR for screenshots and pages with no text layer. Mixed pages use only their text layer.
Check OCR against the cited pages. Unreadable pages and conflicting values appear separately.
Results show up to three matching and three differing examples per field.

To reproduce the offline test, install Pillow, ReportLab and DejaVu Sans.
Run `python3 apps/cli/tests/wish_documents.py target/debug/sluice`.
The generated contract includes a text page, a scan, a blank page and an instruction that must stay inert.

## Send evidence to ChatGPT only with explicit consent

Run `sluice wish --analyze --file terms.md 'When must I give notice?'` for read-only analysis.
Run `sluice wish --analyze` to keep that mode for the entire session.
This mode sends requests, extracted text, source names and attached images to ChatGPT, including on follow-ups.
Keep private material offline unless you have permission to share it.
The CLI rejects extracted text above 120,000 bytes. It disables web search and runs Codex in a temporary directory.
After that limit check, each analysis and review can share identical text across sources. Each source keeps its citation number.
It checks each quotation against the extracted source. A separate Codex process reviews the findings.
The CLI allows one correction before it rejects an unsupported answer. Check the original scans for OCR errors.

## Coding uses the local Codex CLI

Install the [official CLI](https://developers.openai.com/codex/cli/reference) and run `codex login` with ChatGPT.
Check your executable path and any `NEXUS_CODEX_BIN` override before use.
Without a document or `--analyze`, requests and images go to a coding agent. Only use projects you trust.
The CLI requires [ChatGPT authentication](https://developers.openai.com/codex/auth) and uses the installed Codex default model.
`/plans` reads the ChatGPT tier through the Codex app server. Missing plan data leaves the tier unknown.
Set `SLUICE_WISH_MODEL` only to request a specific official model. Unset it to return to the default.
Missing login, unsupported CLI flags or unavailable model access stop the wave. There is no paid API fallback.
Use `/ask chatgpt 1+1`, `/ask claude 1+1`, `/ask grok 1+1` or `/ask gemini 1+1` for independent questions.
Each runs only that provider, without attachments, project context or a coding wave.
The login probe cannot prove inference access or exclude account-side overages. Check spending settings first.
Claude Team requires a first-party Claude login. Verify that your organization disabled extra usage.
Only then set `SLUICE_CLAUDE_TEAM_INCLUDED=confirmed` for that invocation.
Start a coding request with `/consult` to send only its text to [Claude Code](https://code.claude.com/docs/en/cli-reference) for advice.
This requires a supported subscription login. Remove the prefix to continue without Claude.
Use `/grok` for the official Grok CLI or `/gemini` for Gemini through Antigravity (`agy`).
Each prefix selects one consultant. The consultant runs in a temporary folder before Codex starts.
Use trusted CLI profiles only. These tools can read local settings. Grok and Gemini receive text as command arguments.
Grok needs disabled API keys and a recognized weekly quota from `grok usage --json`.
Wish does not read Grok credentials. An unavailable service or unknown usage format blocks the call.
Gemini needs a successful `/usage` check and access to `gemini-3.8-flash-high`.
Quota alone does not identify the tier. Disable custom providers and Google AI credits.
Verify included access before setting `SLUICE_GEMINI_INCLUDED=confirmed` for that invocation. A failed check stops the request.

One writer runs by default. Do not start separate writers in the same checkout.
A fresh read-only Codex process reviews each attempt. It must report `PASS` and run a recognized test command with output.
Examples include `cargo test`, `npm test`, `node --test`, `go test` and `pytest`.
The CLI checks reported command events, not test coverage. Compound shell commands do not count.
Reviewers run the test separately and use a 2,048-token tool output setting.
Check `/status` for missing test commands, incomplete results, invalid verdicts or an unavailable reviewer.
These states pause the queue without starting a repair. Use `/verify` to retry only the review.
Some suites need writes that the read-only sandbox denies.
A failed review goes back for one repair and a fresh review. A wave times out after 30 minutes.
Inspect partial edits after failures or cancellation. The workflow does not publish changes.

## Check a known report without a second model

Use this experiment only for nonsensitive data exports where policy permits skipping optional review.
Obtain the expected file's SHA-256 from an independent trusted source before sending the query.
Run `sluice wish --experimental-report report-ids.txt SHA256 'List active IDs, sorted, one per line'` with that digest.
Codex runs read-only. Wish compares the final successful command output byte for byte, including its final newline.
Wish creates a new `report-NAME.txt` only on a match. It never overwrites a path or approves a code change.
Use letters, digits, underscores and hyphens in NAME. Finish pending work first.
For unknown answers, mandatory reviews, sensitive data or code changes, use ordinary Wish with independent review.

### Compare three paths on disposable fixtures

Use Python 3.10+, Git and Node on Linux or macOS. Build the CLI first.
These commands use a stand-in for Codex. They make no subscription requests.

```sh
ledger=$(mktemp -d)
python3 -B apps/cli/tests/wish_eval/controls.py target/debug/sluice
python3 -B apps/cli/tests/wish_eval/run.py target/debug/sluice "$ledger" --wave 1
python3 -B apps/cli/tests/wish_eval/run.py target/debug/sluice "$ledger" --wave 2
```

Each wave rotates single-turn Codex, Codex plus read-only review and Wish. Wave two reverses each order.
E01 changes one setting. E03 filters 262,144 CSV rows. Only Wish uses the trusted digest for E03.
E09 blocks the reviewer before inference and then starts a fresh review. Wish uses `/verify` without another writer.
Single-turn Codex has no review to interrupt. Do not count that arm as a successful recovery.
E11 changes a protected field, empties tests, adds files and corrupts results.
The parent grades data against an in-memory reference and checks other files without executing worker output.
This checks final state, excluding Git objects and index. It cannot detect temporary changes.

For live runs, verify included ChatGPT usage and disable overages first. Login status cannot guarantee billing.
Use an isolated `CODEX_HOME` with official ChatGPT login and a fresh private ledger outside the checkout.
Append `--confirmed-included-codex /absolute/path/to/codex` to each runner command only after that check.
The runner requires Codex 0.175.0 and requests `gpt-6.3-astra` at medium effort.
Each wave reserves up to 14 Codex executions. Failed starts consume reservations. The gate refuses repairs and duplicate roles.
Do not change ledger directories to retry. Executions can include multiple model requests.

Save stdout as JSON Lines. Keep failures. Compare each task separately and record the checkout revision alongside the binary hash.
Wall time excludes fixture creation and external grading. The scripted recovery needs no human input.
Compare cached and uncached tokens from reported usage. A fresh directory does not guarantee a cold provider cache.
Count only visible cell events. Zero events cannot establish unsupported or hidden tool activity.
These synthetic tasks do not measure Desktop latency, unbounded repairs or general coding quality.

## Run two or three independent tasks

Start at a clean Git project root. Enter `/swarm fix CSV quoting || test date parsing`.
Use spaces around `||`. Each worker gets a detached Git worktree and the same images.
The workers share no uncommitted files or ignored dependencies. Each worker gets a separate review.
Wish rejects overlapping files. Queue those requests separately.
Wish tests the combined changes before applying one unstaged patch to the original checkout.
If the checkout changes, inspect it before retrying. A second parallel wave needs a clean checkout again.

## Choose LayerFS on Linux

This optional backend uses [LayerFS 2.0.0](https://github.com/Ephemeral-AI-Lab/layerfs/tree/v2.0.0) host mounts, not a security sandbox.
Use only trusted local code. Keep Git as your source of truth.
Install Git, rustup, build-essential, pkg-config, libssl-dev, jq and fuse3. Check access to `/dev/fuse`.
Run these commands from the ADE checkout. The script builds optimized binaries under `target/layerfs` without changing your default toolchain.

```sh
sh build/install-layerfs.sh
export PATH="$PWD/target/layerfs/bin:$PWD/target/debug:$PATH"
export SLUICE_LAYERFS_ROOT="$(mktemp -d)"
```

Choose a private directory outside the target project. Keep these variables in the shell that starts Wish.
Run `sluice wish '/swarm --layerfs fix CSV quoting || test date parsing'` from the target project.
Wish imports a shallow local clone into a new SQLite store for each wave.
It commits each verified worker branch and checks the commit after remounting. Git receives the combined patch.
Wish unmounts workspaces but retains the reported store, including files ignored by Git that workers generated.
Keep secrets out of the mounts. The host daemon exits after its idle period.
If setup fails, Wish reports the reason and uses Git worktrees. After workers start, it never silently replays them.
The bundled `develop-in-layerfs` skill and its MIT license match commit `1a8d46c24de70d217fa95e510c85beb2575ecfc6`.

## Integration baseline

The fork started at `8fda2ec8` with Nexus base `f2c0ef6a`.
Desktop tracks the [Nexus main delta](https://github.com/nexus-xyz/nexus/compare/031d23a0...afa5f979) after v0.15.1 (`031d23a0`, MIT).
The upstream checkpoint is `afa5f97992d09e029f4dcebe5d100e6c33c2f22d`. Its manifest says 0.15.2, not a published release.
Two changes need separate review. The checkpoint skips them permanently unless a maintainer imports them explicitly.
ADE excludes cloud MCP forwarding (`a9a6f521`) to keep Settings credentials on the existing SSH path.
It excludes CLI catalog publishing (`7c089539`) because folder discovery can upload linked files and project instructions.
Open More → Resources to select sessions and stop or archive them together.
Review individual worktrees on the Disk tab before you confirm cleanup. Removing a worktree keeps its branch.
ADE keeps its own contribution rules, workflow triggers and Linux sandbox checks.
The CLI version stays `0.45.1`. Mobile uses `0.1.4`.
Sluice has no stable GitHub release. The bridge targets [the Sluice account and device protocol](https://github.com/raydocs/sluice/commit/8ddd5f80d3b5fead04e30bd102b66bd80a0094d0) at `8ddd5f80`.
See [Gateway account data](SLUICE_ADE_ARCHITECTURE.md#gateway-account-data) for quota and balance availability.
The gateway runs separately. The bridge keeps public model IDs and classifies relay entries for compatible clients.
No gateway source or credentials ship here. Existing Sluice settings, keychain identifiers and storage paths stay in place.

The design uses [FreeHand](https://github.com/microsoft/FreeHand) for queue behavior and [Pi Code Mode](https://github.com/earendil-works/pi/tree/main/packages/coding-agent/src/extensions/codemode) for output filtering as references.
[Rex Pack](https://github.com/boundsj/rex-pack) illustrates local CLI adapters. All three use MIT licenses.
The existing Rust event loop handles these tasks without a second runtime.
Poppler and Tesseract run as separate user-installed executables.
