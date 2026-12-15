<p align="center">
  <a href="https://github.com/raydocs/sluice-ade">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/logo-dark.svg">
      <img src="docs/assets/readme/logo-light.svg" width="260" alt="Sluice ADE">
    </picture>
  </a>
</p>

<p align="center"><strong>The dedicated Agentic Development Environment built for the Sluice node gateway.</strong></p>

<p align="center">
  <img src="docs/assets/readme/hero-light.png" width="830" alt="Sluice ADE desktop application: workspace sidebar with live Sluice Usage Limits, coding agent thread routed through Sluice Node with Privacy Masking, and the Changes workbench showing uncommitted Rust diffs.">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-111113?style=flat-square" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/macOS%20%7C%20Linux%20%7C%20Windows-111113?style=flat-square" alt="Runs on macOS, Linux and Windows">
  <a href="https://github.com/raydocs/sluice-ade"><img src="https://img.shields.io/badge/project-Sluice%20ADE-0284C7?style=flat-square" alt="Sluice ADE"></a>
</p>

<h3 align="center">
  <a href="#quick-start">Quick Start</a> &nbsp;·&nbsp;
  <a href="#features">Features</a> &nbsp;·&nbsp;
  <a href="docs/SLUICE_ADE_ARCHITECTURE.md">Architecture</a> &nbsp;·&nbsp;
  <a href="TRADEMARKS.md">Trademarks</a> &nbsp;·&nbsp;
  <a href="CONTRIBUTING.md">Contributing</a>
</h3>

Sluice ADE is a native, GPU-accelerated Agentic Development Environment for running coding agents (Claude Code, Codex, Cursor, OpenCode, and Antigravity) side by side on your local machine or connected Sluice nodes. Every session gets an integrated workbench with diffs, files, terminals, and browser preview, backed by the [`sluice-bridge`](crates/sluice-bridge) node gateway adapter with unified 5h/7d **Sluice Usage Limits**, reversible local privacy masking, and private `~/.sluice` local state (`0700` dirs / `0600` files).

> **Upstream attribution**: Sluice ADE is an independent, unofficial derivative fork of [nexus-xyz/nexus](https://github.com/nexus-xyz/nexus) rebranded as **Sluice** in accordance with [TRADEMARKS.md](TRADEMARKS.md) while preserving the MIT [LICENSE](LICENSE) and [NOTICE](NOTICE). It is not affiliated with, sponsored by, or endorsed by Nexus Laboratories.

This repository holds the native desktop app (`sluice-desktop` / `Sluice.app` / `sluice-desktop-helper`), the `sluice` command-line tool, the `sluice-bridge` node gateway adapter, and the `apps/mobile` companion app. The desktop interface renders directly on the GPU with [GPUI](https://www.gpui.rs).

## Quick Start

In a Desktop build with an embedded gateway, choose Sign in and approve the code in your Sluice browser account.
Choose Set up later to open Chat without a project, CLI or API key.
Select a model and send a message. Chat uses your Sluice account. Open Chat again from Ctrl+K or Cmd+K.
Open Settings → Billing for quota and recent local calls. These records do not show charges.
Open Sluice Portal to check your browser account, balance and available plans before payment.
If a request fails, check the account and model before retrying. Chat does not switch payment sources.

Packagers must set `SLUICE_DESKTOP_PORTAL` and `SLUICE_DESKTOP_UPSTREAM` to approved HTTPS origins at compile time.
The embedded gateway uses port 3188 and keeps its own data under the Desktop data directory.
It requires exclusive access to the port. Stop any standalone bridge first.
For a standalone bridge, omit both settings and follow the instructions below.
Chat history and agent payment preferences follow the inference key and upstream.
The bridge preserves older unscoped records on disk. Confirm older payment preferences in Settings → Agents and plans before launching.

Use [the wish composer](docs/wishes.md) for offline PDF comparisons or a coding request with independent review.

Build the fast binaries (`sluice`, `sluice-desktop`, `sluice-desktop-helper`, and `sluice-bridge`) from the repository root:

```sh
cargo build -p sluice-bridge -p nexus-cli -p nexus-desktop-gpui --locked --profile fast
```

Start the local Sluice bridge daemon (listens on loopback and persists state in `~/.sluice` with `0700`/`0600` permissions):

```sh
# Local dev mode (loopback /device approval or auto-approve):
SLUICE_BRIDGE_LISTEN="127.0.0.1:3188" \
SLUICE_STATE_DIR="$HOME/.sluice" \
  ./target/fast/sluice-bridge

# Connect to a hosted Sluice gateway + Portal browser login/signup:
SLUICE_URL="https://gw.example.com" \
SLUICE_PORTAL_URL="https://app.example.com" \
SLUICE_AUTH_MODE="portal" \
SLUICE_BRIDGE_LISTEN="127.0.0.1:3188" \
SLUICE_STATE_DIR="$HOME/.sluice" \
  ./target/fast/sluice-bridge
```

Launch Sluice Desktop and sign in from the CLI in another terminal:

```sh
SLUICE_URL="http://127.0.0.1:3188" \
CEF_PATH="$HOME/.cache/nexus-cef" \
  ./target/fast/sluice-desktop

# Optional: authenticate the sluice CLI against the same gateway
SLUICE_URL="http://127.0.0.1:3188" ./target/fast/sluice auth login
```

Sluice prefers `SLUICE_*` environment variables (`SLUICE_URL`, `SLUICE_PORTAL_URL`, `SLUICE_AUTH_MODE`, `SLUICE_CONFIG`, `SLUICE_API_KEY`, `SLUICE_STATE_DIR`) and accepts legacy `NEXUS_*` fallbacks when present. `~/.sluice/bridge.json` also accepts `sluiceUrl`, `portalUrl`, `authMode` (`auto` | `portal` | `local`), and `autoApprove`.

## Features

<table>
<tr>
<td width="50%" valign="top">
  <img src="docs/assets/readme/agents.png" width="100%" alt="Sluice model and route picker showing Claude Code, Codex, Cursor, and Antigravity routed via Sluice Node Gateway with 5h quota status and reasoning/permission controls.">
  <h3>Sluice Node Quota &amp; Routing</h3>
  <p>Run Claude Code, Codex, Cursor, OpenCode, and Antigravity in parallel sessions. Route models through Auto, your own subscription plan, or your Sluice node gateway with live 5h and 7d usage limit enforcement.</p>
</td>
<td width="50%" valign="top">
  <img src="docs/assets/readme/workbench.png" width="100%" alt="Sluice Workbench showing uncommitted Rust changes in crates/sluice-bridge/src/quota.rs and usage_meter.rs.">
  <h3>Workbench Beside Every Session</h3>
  <p>Inspect and review every change without leaving the conversation: live diffs, repository files, integrated terminals, embedded CEF web preview, and GitHub pull request checks and review threads.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
  <img src="docs/assets/readme/sessions.png" width="100%" alt="Sluice sidebar showing project-grouped sessions alongside the live Sluice Usage Limit meter and ~/.sluice profile indicator.">
  <h3>Project Sessions &amp; Live Usage Limits</h3>
  <p>Keep sessions organized by repository and track real-time Sluice node quota consumption and reset countdowns directly in the sidebar meter.</p>
</td>
<td width="50%" valign="top">
  <img src="docs/assets/readme/anywhere.png" width="100%" alt="Sluice execution target selector offering local computer worktrees or Sluice Node execution.">
  <h3>Local Computer or Sluice Node</h3>
  <p>Run sessions locally inside isolated Git worktrees with reversible privacy masking in <code>sluice-bridge</code>, or route execution across connected Sluice nodes.</p>
</td>
</tr>
</table>

**Also included:**

- **Follow from mobile.** The React Native companion app in `apps/mobile` (`sluice://`) connects to your Sluice gateway to monitor sessions and approve actions remotely.
- **Browser-approved device sign-in.** Local loopback device flow (`sluice-bridge /device`) with credentials stored in your OS Keychain (`dev.sluice.desktop`) or `0600` local state under `~/.sluice`.
- **Chat with multiple models.** Streaming Markdown answers with syntax highlighting, Auto routing, or pinned provider/model overrides.
- **Quick-ask tray integration.** Lives in your macOS menu bar or desktop tray (`Sluice.app`) for instant session capture via global shortcut.
- **MIT open source.** All Sluice ADE crates and apps in this repository remain MIT licensed.

## How it works

Sluice ADE is organized into modular Rust crates and native binaries while retaining internal `crates/nexus-*` package names for clean upstream rebase tracking:

- **`apps/desktop`** (`nexus-desktop-gpui`, binary `sluice-desktop` & `sluice-desktop-helper`): GPUI desktop UI, sidebar, workbench, tray, deep links (`sluice://`), and out-of-process CEF browser integration.
- **`apps/cli`** (`nexus-cli`, binary `sluice`): Terminal workflows, agent launchers, recordings helper, and gateway auth/status management.
- **`crates/sluice-bridge`** (binary `sluice-bridge`): Local Sluice node gateway adapter handling `/v1/sluice/usage` quota reconciliation, `/v1/allowance`, reversible local privacy masking, and `~/.sluice` persisted state.
- **`crates/nexus-*`**: Shared core client, host service, workbench state machine, and local agent integrations (`nexus-client`, `nexus-desktop-core`, `nexus-workbench`, `nexus-host`, `nexus-remote`).

See [docs/SLUICE_ADE_ARCHITECTURE.md](docs/SLUICE_ADE_ARCHITECTURE.md), [ARCHITECTURE.md](ARCHITECTURE.md), and the [contributor guide](docs/guides/contributing.md) for layout rules.

| Path | What it is |
| --- | --- |
| `apps/desktop` | Nexus Desktop. |
| `apps/cli` | The `nexus` CLI. See [The `nexus` CLI](#the-nexus-cli). |
| `apps/mobile` | The phone app. See [The mobile app](#the-mobile-app). |
| `packages/kit` | `@nexus/kit`, the TypeScript kit the phone app uses. |
| `crates/` | The shared Rust crates. See [Crates](#crates). |
| `vendor/` | Patched copies of GPUI's crates and `global-hotkey`. See [vendor/README.md](vendor/README.md). |

## Build from source

You need Rust installed via [rustup](https://rustup.rs) matching `rust-toolchain.toml`, plus platform system dependencies:

| Platform | What to install |
| --- | --- |
| macOS | Xcode command line tools (`xcode-select --install`), then `brew install cmake ninja` |
| Linux (Debian, Ubuntu) | `sudo apt install build-essential clang cmake libfontconfig-dev libfreetype-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libvulkan1 ninja-build libasound2-dev libgtk-3-dev libayatana-appindicator3-dev` |
| Linux (Arch) | `sudo pacman -S base-devel clang cmake fontconfig freetype2 wayland libxkbcommon libxkbcommon-x11 libxcb vulkan-icd-loader ninja alsa-lib gtk3 libayatana-appindicator`, plus your GPU Vulkan driver |
| Windows | Microsoft C++ Build Tools ("Desktop development with C++") and Ninja |

Run the release build from the repository root:

```sh
cargo run -p nexus-desktop-gpui --bin sluice-desktop --locked --release
```

For faster local iteration, use the `fast` profile:

```sh
cargo run -p nexus-desktop-gpui --bin sluice-desktop --locked --profile fast
```

Two optional environment variables speed up repeated local builds:

- `CEF_PATH=$HOME/.cache/nexus-cef` reuses a single downloaded Chromium Embedded Framework (CEF) bundle across checkouts.
- `NEXUS_BUILD_SHA=local` avoids recompiling version-stamped targets on every local commit.

### Stand-in logos

Some logos are not in this repository, because they are not cleared for open-source use.
The repository's `.cargo/config.toml` sets `NEXUS_HELD_STAND_INS=1`, so `build.rs` draws a plain stand-in for each
missing logo. A build from source therefore shows stand-ins where an official package shows those logos.
The tests that check a real logo's drawing skip in such a build.

### Prebuilt rich-text renderer

`apps/desktop/rich-text/assets/renderer.js` and `renderer.css` are prebuilt files. The app loads them in its
embedded browser to draw rich Markdown, with math and diagrams. Their source is not published yet. We plan to
publish it later.
The third-party packages in the bundle, and their licenses, are listed in `renderer.js.packages.json` beside them.

## The `nexus` CLI

`apps/cli` is the `nexus` command-line tool. It signs in to Nexus, chats with models, starts coding agents
(`nexus claude`, `nexus codex`), manages a team's settings, and runs the Nexus MCP server (`nexus mcp`).
It needs the same Rust toolchain as the app, but not the app's system packages.

Build and run it from the repository root:

```sh
cargo run -p nexus-cli --locked -- help
```

Build it on its own, with `-p nexus-cli`, not with `--workspace`. The desktop app turns on features of shared crates
that the CLI leaves off, so a workspace build gives a different CLI.

## Crates

The crates in `crates/` are shared by the app and the CLI. Five are meant for crates.io (`publish = ["crates-io"]`).
None is published there yet.

| Crate | What it is |
| --- | --- |
| [`nexus-client`](crates/nexus-client) | The client core for the Nexus API: HTTP, sign-in, config, streaming. |
| [`nexus-agents`](crates/nexus-agents) | The coding agents Nexus launches, and the facts about each one. |
| [`nexus-providers`](crates/nexus-providers) | How a coding agent's session is reached and paid. Plain values, no I/O. |
| [`nexus-local-agents`](crates/nexus-local-agents) | What this machine has of each coding agent: binary, version, sign-in. |
| [`nexus-agent-memory`](crates/nexus-agent-memory) | Local memory notes that coding agents share. |

The other crates (`nexus-workbench`, `nexus-host`, `nexus-remote` and the `nexus-desktop-*` crates, among others) are
internal to this repository and are not published. Each of the five has a README with a short example.

## The mobile app

`apps/mobile` is the Expo (React Native) companion app configured for Sluice (`slug: sluice`, scheme `sluice://`) using the TypeScript workspace kit in `packages/kit`:

```sh
cd apps/mobile
npm ci
npx expo run:ios       # needs Xcode; or run:android with Android Studio
```

Configure mobile gateway endpoints via `apps/mobile/app.config.ts` and environment variables (`SLUICE_URL` / `NEXUS_MOBILE_*`). Repository TypeScript and Vitest checks run from the root:

```sh
npm ci
npm test
npm run typecheck:kit
(cd apps/mobile && npm run typecheck)
```

## Contributing

Bug reports, fixes, and pull requests are welcome at [github.com/raydocs/sluice-ade](https://github.com/raydocs/sluice-ade). Please read [CONTRIBUTING.md](CONTRIBUTING.md) and follow the [Code of Conduct](CODE_OF_CONDUCT.md). See [SUPPORT.md](SUPPORT.md), [CHANGELOG.md](CHANGELOG.md), [SECURITY.md](SECURITY.md), [PRIVACY.md](PRIVACY.md), and [GOVERNANCE.md](GOVERNANCE.md) for project policies.

## License

Sluice ADE is licensed under the [MIT license](LICENSE), preserving upstream notices in [NOTICE](NOTICE) and following [TRADEMARKS.md](TRADEMARKS.md). Third-party agent names and marks shown in documentation refer solely to the external coding agents supported by the workspace and remain the property of their respective owners.
