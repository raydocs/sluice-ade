# Sluice wishes

Use `sluice wish` in a terminal to compare documents locally or request changes in a trusted project.
Build the CLI with `cargo build --locked -p nexus-cli`.
Run `target/debug/sluice wish` from the repository root.
Enter queues a request without interrupting the current wave.
Esc stops the current wave. Ctrl+D exits when idle.
The queue lives in memory. Existing chat and agent commands keep their own routing and tools.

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
It checks each quotation against the extracted source. A separate Codex process reviews the findings.
The CLI allows one correction before it rejects an unsupported answer. Check the original scans for OCR errors.

## Coding uses the local Codex CLI

Install the [official CLI](https://developers.openai.com/codex/cli/reference) and run `codex login` with ChatGPT.
Check your executable path and any `NEXUS_CODEX_BIN` override before use.
Without a document or `--analyze`, requests and images go to a coding agent. Only use projects you trust.
The CLI requires [ChatGPT authentication](https://developers.openai.com/codex/auth) and requests `gpt-6.3-astra`.
Missing login, unsupported CLI flags or unavailable model access stop the wave. There is no paid API fallback.
Start a coding request with `/consult` to send only its text to [Claude Code](https://code.claude.com/docs/en/cli-reference) for advice.
This requires a supported subscription login. Remove the prefix to continue without Claude.
Grok and Gemini do not run in this workflow.

One writer runs per session. Do not start separate writers in the same checkout.
A fresh read-only Codex process reviews each attempt. It must report `PASS` and run a recognized test command with output.
Examples include `cargo test`, `npm test`, `node --test`, `go test` and `pytest`.
The CLI checks reported command events, not test coverage. Compound shell commands do not count.
Some suites need writes that the read-only sandbox denies.
A failed review goes back for one repair and a fresh review. A wave times out after 30 minutes.
Inspect partial edits after failures or cancellation. The workflow does not publish changes.

## Integration baseline

The fork started at `8fda2ec8` with Nexus base `f2c0ef6a`.
It incorporates [Nexus Desktop v0.15.1](https://github.com/nexus-xyz/nexus/releases/tag/v0.15.1) (`031d23a0`, MIT).
The CLI version stays `0.45.1`. Mobile uses `0.1.4`.
The Sluice gateway has no tagged release. The bridge targets its `43a6f94209f8fb3bd58401c1b20694b5cd0f5444` catalog and device protocol.
The gateway runs separately. The bridge keeps public model IDs and classifies relay entries for compatible clients.
No gateway source or credentials ship here. Existing Sluice settings, keychain identifiers and storage paths stay in place.

The design uses [FreeHand](https://github.com/microsoft/FreeHand) for queue behavior and [Pi Code Mode](https://github.com/earendil-works/pi/tree/main/packages/coding-agent/src/extensions/codemode) for output filtering as references.
[Rex Pack](https://github.com/boundsj/rex-pack) illustrates local CLI adapters. All three use MIT licenses.
The existing Rust event loop handles these tasks without a second runtime.
Poppler and Tesseract run as separate user-installed executables.
