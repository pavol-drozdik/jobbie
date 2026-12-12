# Admin users list and signup growth Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a paged, filterable, actionable user list to `/users` and total-registered + cumulative signup growth to Analytics.

**Architecture:** One service_role-only SQL function (`admin_users_list`) joins `auth.users` and `profiles`; a new Rust route `GET /admin/users` validates params, calls it and builds a keyset cursor. `admin_analytics_users_breakdown` gains additive keys that the existing analytics route passes through. Vue renders the list in `UsersView` and a growth block in `AnalyticsUsersSection`.

**Tech Stack:** Postgres/Supabase RPC, Rust (axum, serde_json, tokio) in `jobbie-admin/src-tauri`, Vue 3 + PrimeVue + Chart.js (`useAdminChart`) in `jobbie-admin/app`.

**Spec:** `docs/superpowers/specs/2026-12-12-admin-users-list-and-signup-growth-design.md`

## Global Constraints

- Branch `feature/admin-users-list-signup-growth` off `staging`; commit per task; merge + push to `staging` only when all verified (standing workflow).
- Migration: idempotent `create or replace`, `security definer`, `set search_path = public`, `revoke all ... from public`, `grant execute ... to service_role` only.
- `GET /admin/users` requires `Access::admin(&[Scope::Users])` (moderator, super_admin); analytics stays under its existing scope.
- "Registered" = `profiles.is_deleted = false`. Roles are `profiles.role` in (`company`, `individual`); statuses `profiles.account_status` in (`active`, `suspended`, `closed`).
- Page size default 25, max 100. Search `q` max 200 chars.
- UI copy is Slovak, matching existing screens. No bulk actions, no export, no close-account/credits in the list.
- Do not apply the migration to any remote database without the user's approval.

## Review Focus

- Garbage or tampered `cursor` → HTTP 400, never a 500 or a wrong page (Task 2 test).
- `q` containing `%`, `_`, `,`, `'` or `\` is matched literally (Task 1 SQL escaping; Task 2 passes it through unmodified except trim).
- Invalid `role` / `status` / `limit` → 400 (Task 2 tests).
- A profile with no `auth.users` row shows e-mail "—" instead of breaking the list (Task 1 left join; Task 4 renders `—`).
- Analytics when the migration is not applied (`registered_before_period` absent) or the period has no rows → hint text, no crash (Task 5).
- Suspending from a list row refreshes that row/detail without losing the loaded pages (Task 4).

---

### Task 1: Migration — `admin_users_list` and extended users breakdown

**Files:**
- Create: `supabase/migrations/20261212120000_admin_users_list_and_growth.sql`

**Interfaces:**
- Produces: `public.admin_users_list(p_q text, p_role text, p_status text, p_limit int, p_before_created timestamptz, p_before_id uuid) returns jsonb` → `{ "total": bigint, "has_more": boolean, "items": [{ id, email, display_name, company_name, role, app_role, account_status, created_at, last_sign_in_at }] }`, newest first by `(created_at desc, id desc)`, keyset: rows strictly before `(p_before_created, p_before_id)`.
- Produces: `admin_analytics_users_breakdown(p_from, p_to)` additionally returns `total_registered_now`, `total_company_now`, `total_individual_now`, `registered_before_period` (all bigint, not deleted).

- [ ] **Step 1: Write the migration.** Index `idx_profiles_created_at_id on public.profiles (created_at desc, id desc) where not is_deleted`. `admin_users_list` as `language sql stable`, CTEs `params` (trimmed `q`, `lim = least(greatest(coalesce(p_limit,25),1),100)`, `pat` = `'%' || replace(replace(replace(q,'\','\\'),'%','\%'),'_','\_') || '%'`), `filtered` (profiles left join auth.users, `not is_deleted`, optional role/status equality, q matches `p.id::text = lower(q)` **or** `u.email ilike pat` **or** `p.display_name ilike pat` **or** `p.company_name ilike pat` — compare the id as text, never cast `q` to uuid), `page` (keyset filter applied only when both `p_before_*` non-null, `limit lim + 1`). Result: `total` = count of `filtered`, `has_more` = `count(page) > lim`, `items` = first `lim` rows of `page` as jsonb in order. Re-create `admin_analytics_users_breakdown` with the five existing keys unchanged plus the four new keys. `revoke`/`grant` both functions.
- [ ] **Step 2: Review the SQL by reading it once more** for: no cast of user input, escape char order (backslash first), `-` of deleted rows, `stable` + `security definer` + `set search_path = public`.
- [ ] **Step 3: With the user's approval only**, verify against the staging Supabase project inside `begin; ... rollback;` (create the functions, call `admin_users_list(null,null,null,3,null,null)`, a page-2 call using the last item's cursor, `q => '%'`, and `admin_analytics_users_breakdown(now() - interval '30 days', now())`). Expected: 3 items + `has_more: true`; page 2 has no overlap with page 1; `q='%'` returns only profiles whose text contains a literal `%` (normally 0); breakdown contains the four new keys. If approval is not given, mark this step skipped and say so in the final report.
- [ ] **Step 4: Commit** — `git add supabase/migrations/20261212120000_admin_users_list_and_growth.sql && git commit -m "Admin: SQL for paged user list and registered-user totals"`.

### Task 2: Rust — `GET /admin/users` and analytics pass-through

**Files:**
- Modify: `jobbie-admin/src-tauri/src/api/users.rs` (router at lines 20-31; new handler + helpers + `#[cfg(test)] mod tests`)
- Modify: `jobbie-admin/src-tauri/src/api/analytics.rs:233-234` (`users_breakdown` pick)

**Interfaces:**
- Consumes: RPC `admin_users_list` from Task 1; `V::opt_str/opt_int/opt_enum`, `query_map`, `qp`, `Q`, `parse_iso`, `is_uuid` from `crate::util`.
- Produces: `GET /api/admin/users?q&role&status&limit&cursor` → `{ "items": [...as RPC...], "total": n, "next_cursor": string|null }`; `next_cursor` = `"<created_at>|<id>"` of the last item, only when `has_more`.
- Produces (pure, testable): `fn parse_cursor(raw: &str) -> Option<(String, String)>` (both parts validated: `parse_iso` ok and `is_uuid`; returns the original timestamp string and the id); `fn encode_cursor(created_at: &str, id: &str) -> String`; `fn list_rpc_args(q: Option<&str>, role: Option<&str>, status: Option<&str>, limit: i64, cursor: Option<(String, String)>) -> Value` producing the exact RPC param object (`p_q`, `p_role`, `p_status`, `p_limit`, `p_before_created`, `p_before_id`, nulls when absent).

- [ ] **Step 1: Write failing tests** in `users.rs` `mod tests`: `cursor_roundtrip` (`encode_cursor("2026-12-12T10:00:00.123456+00:00", UUID)` → `parse_cursor` returns same pair); `cursor_rejects_garbage` (`""`, `"x"`, `"2026-12-12|not-a-uuid"`, `"nope|<uuid>"`, `"a|b|c"` → `None`); `rpc_args_nulls_when_absent` (all `Value::Null` except `p_limit`); `rpc_args_pass_q_literally` (`q = "50%_off,'\\"` stays byte-identical in `p_q`); and extend `router_merges_without_conflicts` implicitly (existing test in `api/mod.rs`) to cover the new route.
- [ ] **Step 2: Run** `cargo test --manifest-path jobbie-admin/src-tauri/Cargo.toml users::` — Expected: FAIL (functions undefined).
- [ ] **Step 3: Implement** the three helpers and `async fn list(State, HeaderMap, Query<Q>) -> ApiResult<Json<Value>>` registered as `.route("/admin/users", get(list))`: `authorize(... Access::admin(&[Scope::Users]))`; validate with `V` (`q` ≤ 200, `role` enum `company|individual`, `status` enum `active|suspended|closed`, `limit` 1..=100 default 25, `cursor` via `parse_cursor` → on `None` add a validation error so `finish()` returns 400); call `st.supabase.rpc("admin_users_list", args)`; on RPC error return an `ApiError` (reuse how sibling handlers map `PgError`); build the response. In `analytics.rs` add `total_registered_now`, `total_company_now`, `total_individual_now`, `registered_before_period` to the `users_breakdown` `pick` numeric keys.
- [ ] **Step 4: Run** `cargo test --manifest-path jobbie-admin/src-tauri/Cargo.toml` — Expected: all pass, including `router_merges_without_conflicts`.
- [ ] **Step 5: Commit** — `git commit -am "Admin API: paged user list and registered-user totals"`.

### Task 3: Frontend types

**Files:**
- Modify: `jobbie-admin/app/src/types/users.ts`, `jobbie-admin/app/src/types/analytics.ts:72-78`

**Interfaces:**
- Produces: `AdminUserListItem` gains `role: 'company' | 'individual' | null` and optional `last_sign_in_at?: string | null`; `AdminUsersPage = { items: AdminUserListItem[]; total: number; next_cursor: string | null }`; `users_breakdown` gains the four optional numeric keys (`total_registered_now?`, `total_company_now?`, `total_individual_now?`, `registered_before_period?`) — optional so an un-migrated database still type-checks.

- [ ] **Step 1:** make the edits. **Step 2:** `npm --prefix jobbie-admin/app run build` is deferred to Task 5 (types alone do not break the build); run `npx --prefix jobbie-admin/app vue-tsc --noEmit` — Expected: no errors. **Step 3:** commit `Admin UI: types for user list and growth totals`.

### Task 4: `/users` list, filters and row actions

**Files:**
- Modify: `jobbie-admin/app/src/views/UsersView.vue`

**Interfaces:**
- Consumes: `GET /admin/users` (Task 2), `AdminUsersPage` (Task 3), existing `selectUser`, `suspendUser`, `unsuspendUser`, `openInAudit`, `useConfirm`.

- [ ] **Step 1: Implement** (no frontend test runner exists in this app; verification is type-check + manual run in Step 3): a `loadList(reset: boolean)` that calls `/admin/users` with `q`, `role`, `status`, `limit: '25'` and `cursor` when appending; state `rows`, `total`, `nextCursor`, `listLoading`, `listError`. Load on mount and when role/status change; the existing search input sets `q` and reloads the list (pressing Enter / Hľadať) instead of the old single-purpose result table; keep the single-result auto-select. Replace the old "Výsledky" table with the list DataTable: columns Meno/firma, E-mail (`—` when null), Rola, Stav (PrimeVue `Tag`: active green, suspended amber, closed gray), Registrácia, Posledné prihlásenie; header line "`{{ total }}` účtov"; "Načítať ďalšie" button when `nextCursor`. Row action buttons (icon-only with `title`): Detail (`selectUser`), Pozastaviť/Obnoviť (shown by `account_status`; reuse the confirm dialogs; takes the row id, not only `selectedId`; after success patch that row's `account_status` in `rows` and refresh the detail if it is open — do not reset the loaded pages), Audit (`router.push({ name: 'audit', query: { user_id } })`), Podpora (`support-user`), Kopírovať e-mail (`navigator.clipboard`, success message). Keep the detail panel and its existing buttons. Page layout stays `admin-page`; the list takes the full width above the detail panel when one is selected.
- [ ] **Step 2:** run `npm --prefix jobbie-admin/app run build` — Expected: `vue-tsc` and `vite build` succeed.
- [ ] **Step 3: Manual check** (needs the Task 1 migration on a reachable database; if unavailable, say so): `npm --prefix jobbie-admin run dev` or the Tauri dev app; confirm list loads newest-first, filters narrow `total`, "Načítať ďalšie" appends without duplicates, suspend on a test account updates its Tag in place.
- [ ] **Step 4: Commit** — `git commit -am "Admin UI: browsable user list with filters and row actions"`.

### Task 5: Analytics — registered users and cumulative growth

**Files:**
- Create: `jobbie-admin/app/src/utils/signup-growth.ts`
- Modify: `jobbie-admin/app/src/components/analytics/AnalyticsUsersSection.vue`

**Interfaces:**
- Produces: `export function cumulativeSignups(daily: Array<{ day: string; signups: number }>, before: number): Array<{ day: string; total: number }>` (running total starting at `before`, input order preserved) and `export function growthPct(before: number, netNew: number): number | null` (`null` when `before` is 0; otherwise `netNew / before * 100` rounded to 1 decimal).
- Consumes: `summary.timeseries_daily`, `summary.users_breakdown.*` (Task 3), `useAdminChart().mountLine/destroyAll`, `fmtNum`.

- [ ] **Step 1: Write the util** with the two functions above. **Step 2: Verify the util** with a throwaway script run by Node (no test runner in this app): `cumulativeSignups([{day:'d1',signups:2},{day:'d2',signups:0},{day:'d3',signups:3}], 10)` → totals `12, 12, 15`; `cumulativeSignups([], 10)` → `[]`; `growthPct(0, 5)` → `null`; `growthPct(200, 5)` → `2.5`. Expected: all match; do not commit the script.
- [ ] **Step 3: Update the section:** new block "Registrovaní používatelia" above the existing three: big number `total_registered_now` with Firmy / Jednotlivci lines; "Nové v období" = sum of `timeseries_daily.signups` with `growthPct(registered_before_period, netNew)` shown as "+x %"; cumulative line chart (canvas, `chart-box`, re-rendered on `summary` change, `destroyAll` on unmount). If `registered_before_period` or `total_registered_now` is undefined show "Spustite migráciu `20261212120000_admin_users_list_and_growth.sql`." instead of the numbers; if `timeseries_daily` is empty show "Žiadne registrácie v období." and no chart.
- [ ] **Step 4:** run `npm --prefix jobbie-admin/app run build` — Expected: success. **Step 5: Commit** — `git add -A jobbie-admin/app && git commit -m "Admin UI: registered users total and cumulative signup growth"`.

### Task 6: Docs and changelog, final verification

**Files:**
- Modify: `docs/admin-desktop.md` (endpoint table after the `/api/admin/users/search` row; `**Účty:**` paragraph; analytics summary paragraph), `docs/changelog.md` (new entry at top, same style as existing: date, why, bullets), `jobbie-admin/README.md` only if it lists endpoints.

- [ ] **Step 1:** document `GET /api/admin/users` (params, `users` scope, response shape) and the migration; update **Účty** (list, filters, row actions) and the analytics paragraph (`users_breakdown` new keys, cumulative chart). Changelog entry dated 2026-12-12 with the note that the migration must be applied before the screens show data.
- [ ] **Step 2: Final verification:** `cargo test --manifest-path jobbie-admin/src-tauri/Cargo.toml` and `npm --prefix jobbie-admin/app run build` both pass; `git status` clean apart from `.claude/`.
- [ ] **Step 3: Commit** — `git commit -am "Docs: admin users list and signup growth"`. Merge to `staging` and push only after the user has confirmed the migration is applied or accepts shipping without that check.
