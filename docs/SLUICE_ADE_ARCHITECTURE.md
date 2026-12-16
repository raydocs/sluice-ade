# Sluice ADE Architecture Blueprint (`nexus-xyz/nexus` + `raydocs/sluice`)

> Dedicated Harness Agentic Development Environment (ADE) built on the MIT-licensed `nexus-xyz/nexus` native GPUI desktop/CLI/mobile client family and powered by `raydocs/sluice` multi-protocol AI gateway.

---

## 1. Three-Layer Architecture

```text
+-------------------------------------------------------------------------+
| Layer 3: Harness Extensions (Phase 2-3, Sidecar / MCP / Native Plug-ins)|
|   - Fusion 3-Model Blind Review (oracle_review MCP + GPUI view)         |
|   - Reversible Privacy Shield (live in Phase 1 inside sluice-bridge)    |
|   - AFK Remote Approval & Dispatch Bot (Feishu WS / Telegram / Slack)   |
|   - macOS Dynamic Turn Island (MIT Swift companion on app_socket)       |
|   - Mobile Client (apps/mobile Expo -> deployed sluice-bridge HTTPS)    |
+-------------------------------------------------------------------------+
                                    ^
                                    | MCP / App Socket / HTTPS
                                    v
+-------------------------------------------------------------------------+
| Layer 2: Sluice ADE Client (forked from nexus-xyz/nexus; see TRADEMARKS.md) |
|   - `sluice-desktop` / `sluice-desktop-helper` (package `nexus-desktop-gpui`)  |
|   - `sluice` CLI (`sluice`, `sluice __agent`; package `nexus-cli`)             |
|   - Minimal upstream delta:                                             |
|     1. Local/BYO mode unlocked by default (`LocalProvidersOptIn`)       |
|     2. Optional custom `base_url` on `ApiKeySetting` / `VendorKey`      |
|        for direct Sluice Anthropic/OpenAI routing without a bridge      |
|     3. Architecture ratchet & `unsafe_code = "forbid"` preserved        |
+-------------------------------------------------------------------------+
                                    ^
                                    | Nexus OpenAPI 3.1 + SSE
                                    v
+-------------------------------------------------------------------------+
| Layer 1: Sluice-Backed Nexus Gateway (`crates/sluice-bridge` -> Go)     |
|   - Local/Self-Hosted `axum` adapter speaking Nexus OpenAPI `/v1/*`     |
|   - Reversible Privacy Masking Shield on outbound model payloads & SSE  |
|   - State persisted under `~/.sluice` (dirs 0700 / files 0600)          |
|   - `SLUICE_*` env vars preferred (with `NEXUS_*` fallbacks)            |
|   - Node gateway usage limits (`/v1/allowance`, `/v1/quota/reconcile`)   |
|   - Proxies inference strictly to `raydocs/sluice` (`/v1/messages`,     |
|     `/v1/responses`, `/v1/chat/completions`, `/v1/models`)              |
|   - Future graduation path: mirror routes into `sluice/plugins/nexus-*` |
|     without touching `credit_ledger`, `allow_micro`, P2C, or Rendezvous |
+-------------------------------------------------------------------------+
```

---

## 2. Phase 1 OpenAPI Endpoint Coverage (`crates/sluice-bridge`)

| Endpoint | Method(s) | Purpose | Backing Source |
|---|---|---|---|
| `/v1/auth/device` | `POST` | RFC 8628 device code grant start | Upstream Sluice Portal `/portal/api/device/start` (when `SLUICE_PORTAL_URL` / `SLUICE_AUTH_MODE=portal`), else local `/device` UI |
| `/v1/auth/token` | `POST` | Device grant polling -> personal token (`nxp_sluice_*`) | Upstream Sluice Portal `/portal/api/device/poll` -> per-user `raw` key + local `tokens.json` (`0600`) |
| `/v1/auth/whoami` | `GET` | Token introspection (`kind: "person"`) | Portal user identity or local profile |
| `/v1/auth/logout` | `POST` | Revoke active token | Local state |
| `/v1/auth/tokens` | `GET`, `POST`, `DELETE /{id}` | List / create / revoke personal tokens | Local state |
| `/v1/tenants/me` | `GET` | Signed-in person, role, org, teams | Local state (`Sluice` workspace profile) |
| `/v1/orgs`, `/v1/orgs/settings`, `/v1/orgs/members`, `/v1/teams`, `/v1/modules` | `GET` | Org/team/module metadata for Desktop & CLI | Local state |
| `/v1/models` | `GET` | Model catalog (`?status=all` / `supported`) | Live Sluice `<SLUICE_URL>/v1/models` + TTL cache + fallback |
| `/v1/providers`, `/v1/keys/providers` | `GET` | Provider list & rates for Models > Providers | Derived from Sluice capabilities |
| `/v1/agents/access` | `GET`, `PUT` | Per-agent routing (`gateway` vs `subscription`) | Local state (`agent_access.json`, `0600`) |
| `/v1/agents/sessions`, `/{id}/end`, `/{id}/heartbeat`, `/{id}/usage` | `GET`, `POST` | Code session lifecycle & telemetry | Local state (`agent_sessions.json`, `0600`) |
| `/v1/spend`, `/v1/billing` | `GET` | Gateway account summary | Sluice quota windows and local call count |
| `/v1/spend/calls`, `/v1/analytics/usage` | `GET` | Local call history | Records for the active key and upstream only |
| `/v1/budgets`, `/v1/people/me/budget` | `GET` | Bridge limits | Local operator settings |
| `/v1/notifications`, `/v1/notifications/settings`, `/v1/diagnostics/errors` | `GET`, `PUT`, `POST` | Inbox / settings / client error sink | Local state (empty/no-op safe defaults) |
| `/v1/anthropic/v1/messages`, `.../count_tokens`, `.../models` | `POST`, `GET` | Claude Code & Anthropic SDK relay + Privacy Mask | Sluice `/v1/messages` + `x-nexus-session` affinity |
| `/v1/openai/v1/responses`, `.../models` | `POST`, `GET` | Codex & OpenAI Responses relay + Privacy Mask | Sluice `/v1/responses` |
| `/v1/chat/completions` | `POST` | OpenAI Chat Completions relay + Privacy Mask | Sluice `/v1/chat/completions` |
| `/v1/chat/sessions*` | `GET`, `POST`, `PATCH`, `DELETE` | Nexus Chat & Mobile conversations + SSE + `/rewind` | Local state + Sluice `/v1/chat/completions` stream |

---

### Gateway account data

For [packaged Desktop](../README.md#quick-start), configure both service origins at build time. Desktop starts the bridge before it restores credentials.
Otherwise start `sluice-bridge` with your upstream `SLUICE_URL` and Portal settings in its own environment.
Portal mode rejects arbitrary direct keys. Use device login or a configured operator credential.
Desktop, Host and CLI default to `http://127.0.0.1:3188`. Keep client URL overrides separate from the upstream address.
Sign in through Desktop or run `sluice auth login`. Each client keeps its own sign-in.
Open Settings → Billing or run `sluice spend` or `sluice billing`.

The bridge uses the inference key for `/api/oauth/usage` and `/v1/usage`.
It caches quota for 15 seconds. Concurrent reads for the same upstream and key share one refresh.
It can also read recent rate limits from successful inference responses.
`sluiceQuota` reports windows, reset times and upstream errors. `sluiceAccount` identifies a Portal user when available.
`sluiceCalls` counts matching entries among the latest 500 bridge records. Older entries without a credential scope stay private.
`sluiceRecent` lists up to three matching results. Chat, agent sessions and payment preferences use the same account boundary.
An older payment choice without an account blocks that agent until you choose again in Settings → Agents and plans.
Changing the key starts a separate history. Local limits apply to the bridge and do not represent account credit.
Use `sluice spend --by model` for local call and failure counts. Local reports do not support date or team filters.
Sign in again after rotating the bridge key. Reissue old local tokens without a verified key binding.
The bridge keeps existing files. It never assigns an unbound token to a new operator.

Device login alone cannot read a wallet. On supported Portals, open Settings → Billing → Authorize once.
Match the ten characters in your signed-in Portal. Approve there, then select Read statement within two minutes.
Revoke in Portal before reading. Refresh clears the displayed snapshot. Each new read needs new approval.
Desktop shows the CNY balance including credits and up to three signed changes, separate from inference quota.
The local bridge accepts `POST /v1/billing/statement` only from the original device login for the issuing Portal.
Sign in again for older credentials. Use Portal directly if the service lacks single-read support.
The compatibility endpoint returns a fixed zero for credits. Never use that value for billing.
Use the signed-in Portal for account totals. Official provider plans keep their own allowances.
Desktop shows remaining quota separately from local activity. It marks missing figures as unavailable.
When the default bridge returns HTTP 402 before acceptance, Chat offers **View billing** without retrying.
Chat restores the direct draft or holds the queued request. The bridge excludes rejected questions from later turns.
While a turn runs, the bridge returns HTTP 409 for another send or rewind in that chat.

## 3. Thin-Fork & Safety Guardrails

1. **Rebase Hygiene**: Never add raw `"/v1/` literals or `std::env::var("NEXUS_...")` calls inside `apps/desktop/src/`; keep `python3 apps/desktop/scripts/architecture_check.py` passing at zero regressions.
2. **Sluice Core Boundary**: `raydocs/sluice` financial double-entry ledgers (`credit_ledger` / `allow_micro`), P2C scheduler, and Rendezvous hash affinity remain untouched.
3. **File Permissions**: `~/.sluice` (or `SLUICE_STATE_DIR`) directories are enforced `0700`; persisted JSON state files are `0600`.
4. **Product Identity & Upstream**: Rebranded to Sluice (`Sluice.app`, `dev.sluice.desktop`, `sluice://`) per `TRADEMARKS.md`, preserving `LICENSE`, `NOTICE`, and internal `crates/nexus-*` package names for rebase hygiene.
5. **Error Transparency**: Upstream `401`/`403`/`429`/`529` responses on `/v1/anthropic/*`, `/v1/openai/*`, and `/v1/chat/completions` are forwarded faithfully without masking upstream status codes.
6. **Clean-Room Licensing**: MIT/Apache-2.0 compatible code only; no GPL-3.0 code or proprietary binaries.
