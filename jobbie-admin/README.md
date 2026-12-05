# JOBBIE Admin (desktop)

Local-only admin panel for platform operators. **Not** deployed as a public website. It is a
**Tauri 2** desktop app for Windows and macOS: a single native binary that contains the Vue UI and
an **in-process Rust admin API** bound to `127.0.0.1`.

> **2.0 rewrite:** the Electron shell + separately spawned NestJS API (1.x) was replaced because the
> API child process often failed to start (Node/native-module ABI issues with `ssh2`, slow boot,
> port races). Now there is no child process. The API starts with the window, in the same
> executable, and every endpoint keeps the same paths and response shapes.

## Layout

| Path | Role |
|------|------|
| `src-tauri/` | Rust: Tauri shell + admin API (axum) — `src/api/*.rs` one module per area |
| `app/` | Vue 3 + Vite + PrimeVue UI (unchanged) |
| `build/` | Icon sources; CI writes `api.env` / `github-update-token` here (git-ignored) |
| `scripts/` | Packaging helpers (env bundle, version, icons, smoke test) |

API modules: `audit`, `moderation`, `users` (detail, billing, credits grant, GDPR export, account
close, suspend), `promo` (campaigns + codes), `content` (overview, jobs/ads, applications, chat,
cookie-consent log), `withdrawals`, `notifications`, `blog`, `storage`, `analytics` (KPIs +
PostHog / GA4 / Search Console / Clarity), `infrastructure` (VPS over SSH via pure-Rust `russh`).

## Screens

- **Prehľad**: KPIs, open reports, failed payments (7d), your recent audit, quick links
- **Infra**: staging + production VPS health, CPU/RAM/disk, Docker stats, Prometheus gauges, history charts, backend replicas (super_admin: scale / restart)
- **Podpora**: UUID search, job/ad/user detail, unpublish, billing ledger, credit grants, GDPR export / account close
- **Analytics**: funnel, revenue, cohorts, latency, search KPIs, external web analytics
- **Audit**: `audit_events` filters, CSV/JSONL export, HMAC chain verification
- **Moderácia**: SLA queue, claim, dismiss/hide with resolution codes
- **Účty**: search, suspend / unsuspend
- **Upozornenia**: in-app broadcast with recipient count
- **Blog**: CRUD + publish, image uploads (sniffed + size-checked server-side)
- **Export ponúk**: published job offers → CSV/JSON; filter and mark which were already posted to Facebook
- **Promo kampane**, **Odstúpenie od zmluvy**, **Cookie log**

## Auth

1. Login: the UI posts email/password to the local API (`POST /api/auth/login`), which calls Supabase GoTrue.
2. The UI sends `Authorization: Bearer <access_token>` on every API call.
3. The API verifies the JWT (HS256 secret or JWKS), requires `profiles.app_role = 'admin'`, then checks
   the role scope (`profiles.admin_role`: `super_admin` all, `moderator`, `analyst`; empty → super_admin) and, for
   sensitive actions, a **recent login** (`auth_time`/`iat` within `ADMIN_RECENT_LOGIN_MINUTES`, default 120).

## Setup (development)

Prerequisites: Node 22+, Rust stable (`rustup`), and on Windows the WebView2 runtime (preinstalled on Windows 11).

```bash
cd jobbie-admin
cp .env.example .env          # Supabase URL, service role, anon key, JWT secret, audit secret
cp app/.env.example app/.env
npm run install:all
npm run dev                   # Vite on :5199 + Tauri window; API on 127.0.0.1:3099
```

`npm run dev` also reads a legacy `jobbie-admin/api/.env` if you still have one from 1.x (values in
`jobbie-admin/.env` win).

Tests: `npm test` (Rust unit tests: auth/scopes, audit hash parity with Node, validation, sanitizer,
promo eligibility, infra parsers, updater release picking). Smoke: `npm run smoke` (GET `/health`).

## Configuration (installed app)

Config is layered; later layers win, and **empty or placeholder values never override** earlier ones:

1. `<install dir>/resources/api.env`: bundled by the CI release
2. `%APPDATA%\JOBBIE Admin\.env` (Windows) / `~/Library/Application Support/JOBBIE Admin/.env` (macOS)
3. `.env` next to the executable (portable)
4. file named by `JOBBIE_ADMIN_ENV`

If required keys are missing, the app shows which ones and an **Otvoriť priečinok konfigurácie**
button (creates a commented `.env` template). Required: `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`,
`SUPABASE_ANON_KEY`, `SUPABASE_JWT_SECRET`, `AUDIT_CHAIN_SECRET`. All optional keys are listed in
[`.env.example`](.env.example).

Port: `ADMIN_API_PORT` (default 3099). If it is busy, the app uses the next free port up to +10 and
tells the UI which one; a stale process on 3099 no longer blocks startup.

Logs: the last 200 lines are shown in the startup banner on failure; set `JOBBIE_ADMIN_LOG=debug` for more.

## Build & release

Local installer (on the target OS):

```bash
npm run build                 # Windows → src-tauri/target/release/bundle/nsis/*-setup.exe
                              # macOS   → src-tauri/target/release/bundle/{macos,dmg}/
```

Local builds bundle empty `api.env` / `github-update-token` unless you run `npm run env:packaged`
and `npm run update:token` first (same env vars as CI).

**GitHub Actions** ([`.github/workflows/jobbie-admin-release.yml`](../.github/workflows/jobbie-admin-release.yml)):
Actions → **jobbie-admin-release** → Run workflow (version, e.g. `2.0.0`), or push tag `admin-v2.0.0`.
Publishes `JOBBIE-Admin-<v>-Setup.exe`, `JOBBIE-Admin-<v>.dmg` (universal) and
`JOBBIE-Admin-<v>-mac.app.tar.gz` (used by the updater).

Repository secrets (unchanged from 1.x):

| Secret | Required |
|--------|----------|
| `ADMIN_SUPABASE_URL`, `ADMIN_SUPABASE_SERVICE_ROLE_KEY`, `ADMIN_SUPABASE_ANON_KEY`, `ADMIN_SUPABASE_JWT_SECRET`, `ADMIN_AUDIT_CHAIN_SECRET` | yes |
| `ADMIN_GITHUB_UPDATE_TOKEN` (fine-grained PAT, Contents: read-only) | for auto-update |
| `ADMIN_PWA_PUBLIC_URL`, PostHog / GA4 / GSC / Clarity, `VPS_*` | optional |

**Auto-update:** ~12 s after launch the app lists this repo's GitHub Releases (with the bundled
read-only token), picks the newest `vX.Y.Z` release that has an asset for this OS, and asks
(*Stiahnuť / Neskôr*). After download it asks to restart: Windows runs the NSIS installer in passive
mode and relaunches; macOS swaps the `.app` bundle and reopens it.

> **Upgrading from 1.x (Electron):** the old app cannot auto-update to 2.0 (different updater
> format). Install 2.0 once manually; existing `%APPDATA%\JOBBIE Admin\.env` files keep working.
> Uninstall the old "JOBBIE Admin" 1.x entry afterwards if Windows lists both.

## Troubleshooting

| Symptom | Fix |
|---------|-----|
| Banner: missing config keys | Add them to the user `.env` (button in the banner opens the folder), restart |
| `Admin API nedostupné` in dev | Run `npm run dev` (not only Vite); check `jobbie-admin/.env` |
| 403 after login | `profiles.app_role = 'admin'`; scope errors (`Missing admin scope: …`) come from `profiles.admin_role` |
| 403 on sensitive actions | Log in again (recent-login window) |
| `Missing or invalid Bearer token` | `SUPABASE_JWT_SECRET` must match the project (or remove it to use JWKS) |
| Infra: SSH errors | `VPS_*_SSH_HOST/USER` + `VPS_*_SSH_PRIVATE_KEY` (full PEM; `\n` escapes OK) or `VPS_*_SSH_KEY_PATH` |
| macOS „nie je možné otvoriť“ | Right-click → Otvoriť once, or `xattr -cr "/Applications/JOBBIE Admin.app"` |
| Windows SmartScreen | More info → Run anyway (unsigned build) |

### External analytics (optional)

| Source | Env |
|--------|-----|
| PostHog | `POSTHOG_PERSONAL_API_KEY`, `POSTHOG_PROJECT_ID`, `POSTHOG_HOST` |
| GA4 | `GA4_PROPERTY_ID`, `GOOGLE_SERVICE_ACCOUNT_JSON` (Viewer on the property) |
| Search Console | `GSC_SITE_URL`, `GOOGLE_SERVICE_ACCOUNT_JSON` (service account added as a user) |
| Microsoft Clarity | `CLARITY_API_TOKEN` (last 1–3 days only, 10 req/day) |

## Security notes

- The API listens on **127.0.0.1** only, with CORS limited to the app's own origins (`tauri://`, `http://tauri.localhost`, local dev).
- Installers contain the service role key and a read-only GitHub PAT: distribute only to trusted operators; rotate on leak.
- Credits are granted only through the `grant_credits` RPC; account close marks + bans the profile before teardown (fail closed).
- Blog HTML is sanitised server-side (allowlist; only Supabase-hosted blog images kept); uploads are magic-byte sniffed.

Product docs: [docs/admin-desktop.md](../docs/admin-desktop.md).
