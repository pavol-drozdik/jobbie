# Admin desktop app

Platform admin tools were removed from the public PWA (`app-pwa`) and main API (`backend-ts`). They live in [`jobbie-admin/`](../jobbie-admin/) as a **local Tauri 2 desktop app** (since 2.0): one native binary with the Vue UI and an in-process **Rust admin API** (axum) on `127.0.0.1`. The 1.x Electron shell + spawned NestJS API was retired because the API child process often failed to start.

## UI stack

The desktop shell (`jobbie-admin/app/`) uses **Vue 3 + Vite**, **Tailwind CSS v4**, and **PrimeVue 4** (Aura preset with slate surfaces and JOBBIE green primary accent). Layout: collapsible grouped sidebar, top bar with API health + runbook drawer, wide content area (`max-w-screen-2xl`). Shared primitives: `AdminPageHeader`, PrimeVue `DataTable`, `Message`, `ConfirmDialog` (via `useConfirm()`).

## Why separate

- Admin UI is not linked from the consumer PWA.
- Admin API binds to localhost and expects Bearer JWT, not public BFF cookies.
- Reduces attack surface on the production web deployment.

## Operator requirements

| Requirement | Detail |
|-------------|--------|
| `profiles.app_role` | `admin` |
| Recent login | Suspend/moderation/audit export: JWT `auth_time` / `iat` within **`ADMIN_RECENT_LOGIN_MINUTES`** (admin API default **120**; main `backend-ts` remains 15 min) |
| Env | Dev: `jobbie-admin/.env` (from [`.env.example`](../jobbie-admin/.env.example); values from main `backend-ts/.env`: service role, JWT, audit secret) |
| Admin scope | `profiles.admin_role` scopes are enforced on **every** route (2.0). In 1.x several controllers declared scopes without the guard, so e.g. analysts could broadcast; now overview/infra → `overview`, content/withdrawals → `support`, notifications → `notifications`, blog + uploads → `blog`, analytics → `analytics` |

Packaged installs: config layers are bundled `resources/api.env` → `%APPDATA%\JOBBIE Admin\.env` (Windows) / `~/Library/Application Support/JOBBIE Admin/.env` (macOS) → `.env` next to the executable → `JOBBIE_ADMIN_ENV`. Empty/placeholder values never override earlier layers. See [jobbie-admin/README.md](../jobbie-admin/README.md).

## Distribution

| Platform | Command | Artifact |
|----------|---------|----------|
| CI (macOS + Windows) | `.github/workflows/jobbie-admin-release.yml` | GitHub Releases `JOBBIE-Admin-<v>-Setup.exe`, `JOBBIE-Admin-<v>.dmg` (universal), `JOBBIE-Admin-<v>-mac.app.tar.gz` (updater) + bundled `api.env` + auto-update PAT |
| Local (Windows or macOS) | `npm run build` | `jobbie-admin/src-tauri/target/release/bundle/` (NSIS / `.app` + `.dmg`) |

App icons: `jobbie-admin/build/icon.{svg,icns,ico}` → copied to `src-tauri/icons/` by `npm run icons:generate`.

**Share with a friend (Mac):** use **GitHub Releases** (workflow `jobbie-admin-release`) for a pre-configured universal `.dmg` (Apple Silicon + Intel). **Right-click → Otvoriť → Otvoriť** once if Gatekeeper blocks; if macOS says **„nie je možné otvoriť“**, run `xattr -cr "/Applications/JOBBIE Admin.app"`. See [macOS troubleshooting](../jobbie-admin/README.md#troubleshooting-macos--nie-je-možné-otvoriť--gatekeeper).

**Share with a friend (Windows):** same **GitHub Releases** workflow — download `JOBBIE-Admin-*-Setup.exe`. SmartScreen → More info → Run anyway if needed. Full steps: [jobbie-admin/README.md](../jobbie-admin/README.md#github-actions-desktop-release-macos--windows-pre-filled-env).

**Auto-update:** built into the Rust shell (`src-tauri/src/updater.rs`): private GitHub Releases via the read-only `ADMIN_GITHUB_UPDATE_TOKEN` PAT baked at CI build, Slovak confirm dialogs (download, then restart). Windows runs the NSIS installer in passive mode; macOS swaps the `.app` from `*-mac.app.tar.gz`. **1.x (Electron) installs cannot auto-update to 2.0**, so install 2.0 once manually.

**Code signing (optional):** Apple **Developer ID Application** + notarization (Mac) or Windows **Authenticode** (configure `bundle.windows.certificateThumbprint` / `signCommand` in `tauri.conf.json`) reduces OS warnings for wider distribution.

## Endpoints (admin API only)

| Method | Path |
|--------|------|
| GET | `/health` (`ok`, `version`, `recentLoginMinutes`) |
| GET | `/api/admin/overview` |
| GET | `/api/admin/infrastructure` |
| GET | `/api/admin/infrastructure/:envId/history?range=1h\|24h\|2w\|1m` |
| GET | `/api/admin/infrastructure/:envId/backends` |
| POST | `/api/admin/infrastructure/:envId/backends/scale-up` (super_admin, recent login) |
| POST | `/api/admin/infrastructure/:envId/backends/scale-down` (super_admin, recent login) |
| POST | `/api/admin/infrastructure/:envId/backends/:containerName/restart` (super_admin, recent login) |
| GET | `/api/admin/analytics/summary` |
| GET | `/api/admin/analytics/external` |
| GET | `/api/admin/analytics/external/test` |
| GET | `/api/admin/audit/events` (`subject_id`, `event_type` prefix with trailing `.`) |
| GET | `/api/admin/audit/event-types` |
| GET | `/api/admin/audit/export` |
| POST | `/api/admin/audit/verify-chain` |
| GET | `/api/admin/moderation/reports/count` |
| GET | `/api/admin/moderation/reports/open` (enriched previews + `public_url`) |
| POST | `/api/admin/moderation/reports/:id/claim` |
| POST | `/api/admin/moderation/reports/:id/dismiss` (`resolution_code`, `note`; audit `moderation.report.dismissed`) |
| POST | `/api/admin/moderation/reports/:id/hide` (`job_offer`, `company_profile`, `company_ad`, `banner_ad`; audit `moderation.report.content_hidden`) |
| GET | `/api/admin/users` (paged list, newest first: `q` e-mail/name/company substring or UUID, `role`: `company` \| `individual`, `status`: `active` \| `suspended` \| `closed`, `limit` 1–100 (default 25), `cursor`; returns `items`, exact `total`, `next_cursor`; `users` scope; needs migration `20261212120000`) |
| GET | `/api/admin/users/search` |
| GET | `/api/admin/users/:id` |
| GET | `/api/admin/users/:id/billing` |
| POST | `/api/admin/users/:id/grant-credits` (`amount` ≤ 500, `reason`; audit `admin.credits.granted`) |
| POST | `/api/admin/users/:id/export-data` (ZIP; audit `admin.user.data_exported`) |
| POST | `/api/admin/users/:id/close-account` (`confirm_phrase`: `ZMAZAT UCET`; audit `admin.user.account_closed`) |
| POST | `/api/admin/users/:id/suspend` |
| POST | `/api/admin/users/:id/unsuspend` |
| GET | `/api/admin/applications` (`job_id` or `user_id`) |
| GET | `/api/admin/chat/rooms` (`user_id`) |
| POST | `/api/admin/jobs/:id/unpublish` (audit `admin.job.unpublished`) |
| POST | `/api/admin/company-ads/:id/unpublish` (audit `admin.company_ad.unpublished`) |
| GET | `/api/admin/notifications/broadcast/count` (`audience`) |
| POST | `/api/admin/notifications/broadcast` (`audience`: `all` \| `company` \| `individual`) |
| GET | `/api/admin/jobs/:id` |
| GET | `/api/admin/company-ads/:id` |
| GET | `/api/admin/consent/cookie-log` |
| GET | `/api/admin/contract-withdrawals` (`status`, `q`, `from`, `to`, cursor) |
| GET | `/api/admin/contract-withdrawals/export` (`format`: `csv` \| `json`; same filters; recent login) |
| PATCH | `/api/admin/contract-withdrawals/:id` (`status`: `pending` \| `approved` \| `rejected`; recent login; audit `contract.withdrawal.status_updated`) |
| GET | `/api/admin/job-listings` (published job offers; `facebook`: `all` \| `posted` \| `not_posted`, `from`, `to` on `created_at`, `city`, `q` title/employer, cursor; `support` scope) |
| GET | `/api/admin/job-listings/export` (`format`: `csv` \| `json`; same filters; max 10 000 rows; audit `job_listings.exported`) |
| POST | `/api/admin/job-listings/facebook` (`ids` ≤ 500 UUIDs, `posted` bool, optional `post_url` https; upsert/delete `job_offer_facebook_posts`; audit `job_listings.facebook_marked` / `_unmarked`) |
| GET | `/api/admin/payments/summary` (webhooks 7d by status, stuck > 10 min, refunds/disputes 30d, credit fulfilments 30d, stuck invoice e-mails; `billing` scope) |
| GET | `/api/admin/payments/webhooks` (`status`: `received` \| `processing` \| `processed` \| `failed`, `stuck=1`, `type` prefix, cursor) |
| GET | `/api/admin/payments/financial-events` (`category`: `refund` \| `dispute`, cursor) |
| GET | `/api/admin/payments/fulfillments` (cursor) |
| GET | `/api/admin/payments/invoice-emails` (`status`: `sending` \| `sent`, `stuck=1`, cursor; needs migration `20261205140000`) |
| POST | `/api/admin/payments/refund` (`payment_intent_id`, `reason`, `idempotency_key`, optional `amount_cents`; super_admin + recent login; audit `admin.payment.refund_requested` / `admin.payment.refunded`) |
| POST | `/api/admin/payments/webhooks/:event_id/replay` (only `failed` events; super_admin + recent login; audit `admin.payment.webhook_replayed`) |
| POST | `/api/admin/payments/invoice-emails/:invoice_id/release` (deletes a stale `sending` claim; super_admin + recent login; audit `admin.payment.invoice_claim_released`) |
| POST | `/api/admin/users/:id/revoke-credits` (`amount` ≤ 5000, `reason`; billing scope + recent login; audit `admin.credits.revoked`) |
| GET | `/api/admin/subscriptions` (`status`, `plan_id`, `paid=1`, `cancel_at_period_end=1`, cursor; `billing` scope) |
| GET | `/api/admin/billing/catalog` (credit packs, plans, exact per-plan subscription counts) |
| POST | `/api/admin/billing/plans/:id/active`, `/api/admin/billing/credit-packs/:id/active` (`active` bool; recent login; audit `billing_catalog.activated` / `.deactivated`) |
| GET | `/api/admin/security/summary`, `/api/admin/security/events` (`result`: `failed` \| `success`, `email`, `kind`, `ip`, cursor), `/api/admin/security/lockouts` (`all=1`; `users` scope) |
| POST | `/api/admin/security/lockouts/unlock` (`email`; resets `login_attempt_counters`; audit `security.login_unlocked`) |
| GET | `/api/admin/users/:id/sessions` (BFF `api_user_sessions` + `user_device_sessions`, newest 50 each) |
| POST | `/api/admin/users/:id/revoke-sessions` (revoke all active BFF sessions; recent login; audit `security.sessions_revoked`) |
| GET | `/api/admin/newsletter/summary`, `/api/admin/newsletter/subscribers` (`consent`: `yes` (default) \| `no` \| `all`, `status`, `q`, cursor; `notifications` scope) |
| GET | `/api/admin/newsletter/export` (CSV, same filters; recent login; audit `newsletter.exported`) |
| POST | `/api/admin/newsletter/withdraw-consent` (`email`; sets `consent=false`; audit `newsletter.consent_withdrawn`) |
| GET | `/api/admin/ops/jobs` (every `@TrackCronRun` job: last run, last OK, 24 h runs/errors, `state` `ok` \| `error` \| `running` \| `stuck` \| `overdue` \| `never`; `overview` scope) |
| GET | `/api/admin/ops/jobs/runs` (`job`, `status`: `ok` \| `error` \| `running`, cursor) |
| GET | `/api/admin/ops/api/summary` (`days`: `1` \| `7` \| `30`; daily 5xx + per-route rates / p50 / p95 from `api_request_logs`) |
| GET | `/api/admin/ops/api/errors` (5xx rows; `path` prefix, `status`, cursor) |
| GET | `/api/admin/ops/uploads/summary`, `/api/admin/ops/uploads` (`state`: `stuck` (default) \| `failed` \| `processing_failed` \| `processing_stuck` \| `all`, cursor) |
| POST | `/api/admin/ops/uploads/cleanup` (pending uploads > 2 h → storage object removed, `failed`; ≤ 500 per call; super_admin + recent login; audit `ops.uploads_cleaned`) |
| GET | `/api/admin/billing/credits/summary` (outstanding / past-dated credits, by source, top 20 balances; `billing` scope) |
| GET | `/api/admin/billing/credits/dated` (`scope`: `past` \| `30d` \| `all`, `offset`) |
| GET | `/api/admin/users/:id/credit-lots` (all lots of one user, newest 200; `billing` + `support`) |
| GET | `/api/admin/billing/promotions/summary`, `/api/admin/billing/promotions` (`type`: `job` \| `ad`, `state`: `active` \| `ending` \| `ended` \| `all`, cursor) |
| GET | `/api/admin/billing/cv-usage` (`month` `YYYY-MM`; per-company CV database usage vs effective plan limits) |
| GET | `/api/admin/job-alerts/summary`, `/api/admin/job-alerts/never-matched` (`offset`; `analytics` scope) |
| GET | `/api/admin/search` (`q`; people, job offers, company ads; Stripe `cus_` / `sub_` / `pi_` / `in_` / `evt_` only with `billing` scope; `support` scope) |
| GET | `/api/admin/blog` |
| GET | `/api/admin/blog/:id` |
| POST | `/api/admin/blog` |
| PATCH | `/api/admin/blog/:id` |
| POST | `/api/admin/blog/:id/publish` |
| POST | `/api/admin/blog/:id/unpublish` |
| DELETE | `/api/admin/blog/:id` |
| POST | `/api/admin/storage/uploads/init` |
| POST | `/api/admin/storage/uploads/:uploadId/finalize` |

User-facing content reports remain on the main API: `POST /api/reports`. Public blog reads: `GET /api/blog`, `GET /api/blog/:slug` on the main API.

### Analytics summary

`GET /api/admin/analytics/summary?from=&to=&cohort_weeks=&search_days=` returns funnel, MRR/ARR, cohorts, API latency (sampled `api_request_logs`), search KPIs (`search_query_logs`), daily timeseries, marketplace snapshot, users breakdown, and revenue-in-period metrics. Requires migration `20260530120000_admin_analytics_extended.sql` (and earlier `20260503160000_admin_analytics_rpcs.sql`). Search data does **not** require `SEARCH_ANALYTICS_SECRET` in admin `.env` (service_role RPCs). That secret is only for optional `GET /search/analytics/summary` on the public API.

**Prehľad** (`/overview`): open reports count, signups/jobs KPIs (today + 7d), failed Stripe webhooks (7d), last five **your** audit events, quick links.

**Infra** (`/infrastructure`): staging and production VPS — API health latency, host CPU load / RAM / disk (SSH), Docker container stats, optional Nest Prometheus gauges (`GET /metrics` with bearer), **CPU/RAM history charts** (1 h / 24 h / 2 weeks / 1 month). History merges **VPS JSONL** (systemd sampler on each server, read over SSH) with a **local session cache** while the admin API runs. Response includes `history_source`: `vps` | `local` | `mixed`. **Nest inštancie** panel lists each `backend` replica (docker stats) with **super_admin** controls to add/remove one replica or restart a single container (SSH → `scale_backend.sh` / `restart_backend_instance.sh`; audited). SSH runs in-process via pure-Rust `russh` (no native module), and `host_metrics.sh` is compiled into the binary (`HOST_METRICS_SCRIPT_PATH` overrides). Requires `VPS_STAGING_*` and `VPS_PRODUCTION_*` in the admin `.env` (SSH host/user/key from GitHub deploy secrets; `METRICS_BEARER_TOKEN` from each VPS `.env.backend`). Throttled to 6 requests/min. Auto-refresh 60s in UI.

**SSH keys and route:** `VPS_*_SSH_PRIVATE_KEY` may be a normal PEM or one line with `\n`, with or without quotes. With `VPS_*_SSH_JUMP=user@host` the panel goes through that host when the VPS does not answer directly within 2 seconds; the same key must be allowed on both.

**Staging and production on one VPS:** every SSH action runs through `sudo` and is pinned to one stack: staging uses `/srv/jobbie-staging` (project `jobbie-staging`), production `/srv/nestjs-typesense`. Each view lists only its own containers. The SSH user needs passwordless `sudo`. Override folders with `VPS_*_DEPLOY_ROOT`.

**Infra metrics history (VPS sampler):** On each staging/production VPS, enable `jobbie-infra-metrics.timer` (see [`websupport-vps-deployment/README-DEPLOYMENT.md`](../websupport-vps-deployment/README-DEPLOYMENT.md#jobbie-admin-infra-history-sampler-optional)) so `/var/lib/jobbie/infra-metrics.jsonl` is appended every 5 minutes. The admin API reads it via SSH (`VPS_*_INFRA_HISTORY_PATH`, default `/var/lib/jobbie/infra-metrics.jsonl`). Without the sampler, charts only cover samples the desktop app took itself (`history_source: local`; it samples every 5 min while open and persists to `infrastructure-history.json` in the user data folder).

**Podpora** (`/support`): UUID hub; job/ad detail with unpublish + public URL; user detail with billing, applications, chat rooms, grant credits, GDPR export, account close.

**Odstúpenie od zmluvy** (`/contract-withdrawals`): list of consumer withdrawal requests from `/odstupenie-od-zmluvy`; filters by status/date/search; CSV/JSON export (current filters, recent login); per-row status dropdown (pending / approved / rejected) with step-up on PATCH.

**Export ponúk** (`/job-listings`): published job offers (same rules as the public `job_offers_public` view: active, not draft/deleted, employer account open) for sharing on the JOBBIE Facebook page. Filters: created period, Facebook status (default **Ešte nezverejnené na FB**), city, title/employer search. CSV (UTF-8 BOM for Excel; spreadsheet-formula cells neutralised) or JSON export of all matching rows with public `/ponuka/:id` URL and a 280-character plain-text description excerpt. Tick rows → **Označiť ako zverejnené na FB** / **Zrušiť označenie**; per-row copy link. Posting state lives in `job_offer_facebook_posts` (migration `20261205150000_job_offer_facebook_posts.sql`, service_role only).

**Platby** (`/payments`, Financie, `billing` scope): read-only Stripe pipeline health — failed and stuck webhooks (Stripe does not resend one stuck in `processing`), refunds and disputes, credit fulfilments per payment (links to Support → user), invoice e-mails stuck in `sending` past the 15-minute takeover. Each id links to the Stripe dashboard; set `STRIPE_DASHBOARD_TEST_MODE=1` in the admin `.env` for a test-mode (staging) project.

**Platby — actions** (super_admin, recent login, all audited): **Refundovať** on a fulfilment creates a Stripe refund (full or partial; one `idempotency_key` per dialog so a retry cannot refund twice). The admin never touches credits for a refund — the main API's `charge.refunded` webhook reverses them and records the financial event. **Opakovať** on a `failed` webhook re-fetches the event from Stripe, signs it with `STRIPE_WEBHOOK_SECRET` and POSTs it to `BACKEND_WEBHOOK_URL` (e.g. `https://api.jobbie.sk/api/payments/webhook`). **Uvoľniť** on an invoice e-mail stuck in `sending` deletes the stale claim so the next delivery resends it. Needs `STRIPE_SECRET_KEY` (refund/replay), `STRIPE_WEBHOOK_SECRET` + `BACKEND_WEBHOOK_URL` (replay) in the admin `.env`. Support → user detail has **Odpísať kredity** (clawback via `spend_credits`; fails when the balance is too low).

**Predplatné a cenník** (`/subscriptions`, `billing` scope): subscriptions with status/plan/paid/canceling filters; per-plan active / canceling / past-due counts and MRR from active plans. **Cenník** tab lists plans and credit packs with a show/hide toggle (`active`; recent login; audited). Prices, credits and Stripe price ids are not editable here — they change in the DB together with Stripe. Hidden items disappear from the PWA pricing page within the Nest catalog cache TTL (10 min); existing subscribers keep their plan.

**Bezpečnosť** (`/security`, `users` scope): sign-in events from `auth_security_events` (failed / successful, e-mail, IP filters), lockouts from `login_attempt_counters` (Nest: 5 failures → 30 min) with **Odblokovať**. Per-user sessions are on the user detail → **Relácie** tab: BFF sessions and known devices, **Odhlásiť zo všetkých zariadení** (revokes `api_user_sessions` like the PWA's "log out everywhere"; does not ban the account — use suspend for that).

**Newsletter** (`/newsletter`, `notifications` scope): subscribers with MailerLite sync status (`failed` rows are retried by the Nest cron); CSV export of the current filter (default consenting only; recent login; audited); **Odvolať súhlas** for GDPR objections — also unsubscribe the contact in MailerLite, which the admin app does not call.

**Prevádzka** nav group (all roles can read; migration `20261206120000_admin_ops_insights.sql` and a Nest build with `@TrackCronRun` required):

- **Plánované úlohy** (`/ops/jobs`): every Nest cron writes a `cron_runs` row per run (`maintenance/cron-run.recorder.ts`, 30-day retention via `purge-cron-runs`). A job is **Mešká** when it has not started for 1.5× its interval + 10 min (backend down, crons not running on any instance) and **Zaseknutá** when a run is still `running` after max(1 h, interval). **Chyba** only means the job threw — jobs that log a warning and return still show OK. The schedule table lives in `KNOWN_JOBS` (`src-tauri/src/api/ops.rs`); keep it in sync with `@TrackCronRun` names. BullMQ queue counts (waiting / active / delayed / failed) are on the **Infra** card, from the Nest gauge `jobbie_bull_queue_jobs`.
- **API chyby** (`/ops/api`): Nest now stores **every** 5xx in `api_request_logs` (`sampled = false` when outside the sample); rates and latency use sampled rows only (`AUDIT_API_SAMPLE_RATE`, default 2 %), so they are indicative at low traffic. Route stats group UUIDs → `:id` and numbers → `:n`. Click a route to filter the 5xx list; `request_id` matches the `X-Request-Id` response header / backend logs.
- **Uploady** (`/ops/uploads`): `storage_pending_uploads` that were started but never finalised (> 2 h, same cutoff as Nest `PENDING_UPLOAD_MAX_AGE_MS`), failed uploads, and image processing that failed or hangs. **Vyčistiť zaseknuté** does what the hourly `purge-pending-uploads` job does (super_admin, recent login, audited).

**Kredity** (`/credits`, Financie, `billing` scope): outstanding credits from `credit_lots` by source, top balances, and lots that carry an `expires_at`. Credits no longer expire (the expiry cron was removed), but lots granted earlier may still have a date: after it `spend_credits` skips the lot while `profiles.credits` keeps showing it until the next grant/spend recalculates — shown as **Po dátume platnosti**. The screen is read-only. User detail → **Billing** shows that user's lots.

**Propagácie** (`/promotions`, `billing` scope): job (`job_promotions`) and company ad (`company_ad_promotions`) top placements — active, ending within 3 days, ended; credits spent in 30 days.

**CV databáza** (`/cv-usage`, `billing` scope): `employer_cv_monthly_usage` for a month with the company's effective plan (same rule as Nest `CvDatabaseQuotaService`: no paid access → Zadarmo; `agentura` unlimited) and limits from `subscription_plans`. Sorted by highest used/limit ratio; ≥ 80 % flagged. Plans with null limits in the DB fall back to `billing.config.ts` in Nest — those show as "bez limitu" here.

**E-mailové alerty** (`/job-alerts`, Dáta, `analytics` scope): active alerts by frequency, jobs sent per day (30 days), and active alerts older than 14 days that never matched a job.

**Header search** (Ctrl+K): e-mail, name, UUID, job / company ad title, or a Stripe id → jumps to the user, job or company ad detail (Stripe invoices / events → Platby). Needs `support` scope; Stripe ids need `billing`.

**Large exports:** PostgREST caps a response at `max_rows` (1000). Exports page through with `supabase::fetch_all`; the job listings and contract withdrawal exports stopped at 1000 rows before this.

**Analytics — registered users:** `users_breakdown` also carries `total_registered_now` (not deleted; split `total_company_now` / `total_individual_now`) and `registered_before_period`. The **Používatelia** section shows the total, net new accounts in the period with % growth against the pre-period base, and a cumulative daily curve (`registered_before_period` + running `timeseries_daily.signups`). Without migration `20261212120000_admin_users_list_and_growth.sql` these keys are `null` and the section shows a migration hint.

**Analytics UI:** presets 7 / 30 / 90 days and **Vlastné** (custom `from`/`to`, max 366 days); saved presets in `localStorage`; KPI grid shows % change vs prior equal-length period; **Export CSV** from current summary; **Web & marketing** uses `GET /api/admin/analytics/external` (PostHog, GA4, Microsoft Clarity, Google Search Console — each optional via the admin `.env`; **Test pripojenia** → `GET /api/admin/analytics/external/test`). Set `PWA_PUBLIC_URL` (or `JOBBIE_PUBLIC_URL`) for moderation deep links.

**Moderácia** (`/moderation`): oldest-first content-reports queue; `>24h` escalated styling; `resolution_code` on dismiss/hide; optional claim; enriched previews + support links; sidebar badge from `reports/count` (nav hidden on 403). **Skryť obsah** hides the reported entity only (e.g. public profile off) — it does **not** ban login. **Pozastaviť účet** on `company_profile` reports calls `POST /api/admin/users/:id/suspend` (same as Účty). List/count endpoints do **not** require step-up; claim/dismiss/hide POSTs use `@RequireRecentLogin()`.

**Admin roles** (`profiles.app_role` must be `admin` to sign in): `profiles.admin_role` `analyst` (overview/analytics/audit only), `moderator` (+moderation/support/users), `super_admin` (all). Null `admin_role` + `app_role=admin` → super_admin.

**Účty:** paged list of all registered users (newest first; name/company, e-mail, role, status, registered, last sign-in) with role/status filters, a search box (e-mail or name substring, or UUID) and **Načítať ďalšie**. Row actions: detail, **Pozastaviť / Obnoviť** (optional reason from the filter bar, confirm dialog, row updates in place), **Zobraziť v audite** (`/audit?user_id=`), Podpora, copy e-mail. Closing an account, credits and GDPR export stay in Podpora. Deleted profiles are not listed. The list is one SQL function (`admin_users_list`, joins `profiles` and `auth.users`), so e-mail search is a real substring match; there is no export.

**Notifications:** audience `all` / `company` / `individual`; recipient count before send.

### Audit log (desktop UI)

**Audit log** screen: filters (7/30/90d, event type, actor UUID, limit 50–200), detailed table (subject, IP, payload preview; click row for full JSON), **Export CSV** / **Export JSONL** (downloads via Bearer auth; same filters as list), **Načítať ďalšie** (cursor pagination), **Overiť reťazec** (HMAC chain for selected period). List items include `actor_label` from `profiles`. Export CSV columns: id, timestamps, actor, subject, session/device, payload, row_hash. Requires recent login (`@RequireRecentLogin` on audit routes).

Blog cover images use the public `blog-covers` bucket; inline article images use `blog-content`. Both use signed upload init/finalize on admin API only (`purpose`: `blog_cover` | `blog_content`); PWA reads public URLs after server-side HTML sanitization.

### Step-up window (`ADMIN_RECENT_LOGIN_MINUTES`)

Mutation routes (moderation claim/dismiss/hide, user suspend, audit export, …) require a recent login (`Access::recent()` in `src-tauri/src/auth.rs`; JWT `auth_time` or `iat`, not BFF cookies). Moderation **GET** queue/count and **Prehľad** work without a fresh step-up. Re-login if sensitive actions return 403. The desktop API does **not** share `backend-ts`’s 15-minute `api_user_sessions.last_step_up_at` window.

| Setting | Default | Notes |
|---------|---------|--------|
| `ADMIN_RECENT_LOGIN_MINUTES` | `120` | Exposed on `GET /health` as `recentLoginMinutes` for `AdminMfaBanner` |
| Solo operator | `120`–`480` | Longer window is acceptable on localhost-only admin |
| Stricter | `15` | Match main API step-up if desired |

Set in `jobbie-admin/.env` or the packaged operator `.env`; restart the app after change.

## Runbook

See [jobbie-admin/README.md](../jobbie-admin/README.md).

If the UI shows **Admin API unreachable** / `Failed to fetch`, the startup banner lists missing config keys and the last log lines; see [Troubleshooting](../jobbie-admin/README.md#troubleshooting) in the admin README. The API runs inside the app process (no separate server to start), and if port 3099 is busy it falls back to the next free port up to 3109.
