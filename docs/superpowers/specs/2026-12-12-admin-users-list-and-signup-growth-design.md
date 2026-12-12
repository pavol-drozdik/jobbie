# Admin: users list (`/users`) and signup growth (Analytics) — design

Size: small-to-medium change, one feature branch (`feature/admin-users-list-signup-growth`, off `staging`).

## Intent

The operator wants to (1) see and act on registered users from `/users` (Účty), and (2) learn **how fast signups are growing over time and how many accounts are registered**, in Analytics. Today `/users` is search-only and Analytics has no total-registered number or cumulative curve.

## Goals

- Browsable, paged, newest-first user list on `/users` with filters and row actions.
- Analytics "Používatelia" shows total registered accounts, net new in the selected period with % growth, and a cumulative daily curve anchored to the real pre-period total.

## Non-goals / anti-goals

- No bulk actions, no CSV/JSON export of users (personal data in a file; can be added later with recent-login + audit like the newsletter export).
- No close-account or credit actions in the list (they stay in Podpora, which has the typed confirmation).
- Nothing moves into the Moderácia tab (user clarified: the list belongs in `/users`).
- Must not weaken scopes: list needs `users` scope (moderator, super_admin); Analytics stays `analytics` scope.

## Approaches considered

1. Page `profiles` + one Auth lookup per row — no migration, but N calls per page and no partial e-mail search.
2. Page the Supabase Auth user list + join profiles — one call for e-mails, but role/status filters and totals are awkward.
3. **Chosen (user delegated the how):** one `service_role`-only SQL function joining `auth.users` and `profiles`. Gives filters, partial e-mail search, exact total, stable keyset order. Needs a migration, which Analytics already requires.

## Design

**Migration** `supabase/migrations/<timestamp>_admin_users_list_and_growth.sql` (idempotent, `create or replace`, `security definer`, `set search_path = public`, `revoke ... from public`, `grant execute ... to service_role`; per `.cursor/rules/database-engineering.mdc`):

- `admin_users_list(p_q text, p_role text, p_status text, p_limit int, p_before_created timestamptz, p_before_id uuid)` → jsonb `{ items, total }`. Items: `id, email, display_name, company_name, app_role/role, account_status, created_at, last_sign_in_at`. Excludes `is_deleted`. `p_q` matches e-mail / name / company by escaped `ilike` substring or exact UUID. Keyset on `(created_at desc, id desc)`; limit clamped 1–100 (default 25). `total` is the filtered count.
- Extend `admin_analytics_users_breakdown` (additive keys only, no breaking change): `total_registered_now`, `total_company_now`, `total_individual_now` (not deleted), `registered_before_period` (created before `p_from`, not deleted).

**Rust** (`jobbie-admin/src-tauri/src/api/users.rs`): `GET /admin/users` (`q`, `role`, `status`, `limit`, `cursor`), `users` scope, validated via `V`, returns `{ items, next_cursor, total }`. Registered **before** `/admin/users/{id}` so the static path wins. `analytics.rs`: add the new keys to the `users_breakdown` `pick`.

**Vue** (`UsersView.vue`, `types/users.ts`, `types/analytics.ts`, `AnalyticsUsersSection.vue`):
- `/users`: list DataTable under the search box (name/company, e-mail, role, status, registered, last sign-in), role + status filters, "Načítať ďalšie". Search box filters the list via `q`; selecting a row opens the existing detail panel.
- Row actions: Detail, Pozastaviť / Obnoviť (existing confirm dialog, optional reason, reload row), Audit, Podpora, Kopírovať e-mail.
- Analytics: total registered (company / individual), net new in period + % growth vs `registered_before_period`, cumulative line chart built from `timeseries_daily.signups` + `registered_before_period`. Uses existing `useAdminChart` and date-range presets. Empty/migration-missing state shows a hint, like the existing growth section.

**Docs**: update `docs/admin-desktop.md` (endpoint table, Účty + analytics paragraphs) and add a `docs/changelog.md` entry.

## Constraints

- E-mails and last sign-in come from `auth.users`; only the Rust admin API (service role, localhost) reads them.
- Suspend/unsuspend keep `@RequireRecentLogin` behaviour and audit events already implemented.
- "Registered" = `profiles` not `is_deleted`; suspended and closed accounts still count and are shown in the existing Účty breakdown.

## Left to the builder

Exact column widths and labels (Slovak, matching existing screens), cursor encoding, page size default, chart colours, test layout (Rust unit tests for param validation/cursor; SQL checked against staging).
