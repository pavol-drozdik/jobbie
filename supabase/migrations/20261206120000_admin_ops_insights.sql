-- Admin desktop "ops insights": scheduled-job run history, honest API error logging, and
-- service_role-only aggregate RPCs for the admin screens (jobs, API errors, credit balances,
-- promotions, job alerts). Aggregates run in SQL because PostgREST caps responses at max_rows.

-- ---------------------------------------------------------------------------
-- 1. cron_runs — one row per scheduled-job execution (written by Nest @TrackCronRun)
-- ---------------------------------------------------------------------------
create table if not exists public.cron_runs (
  id uuid primary key default gen_random_uuid(),
  job_name text not null check (char_length(job_name) between 1 and 100),
  instance text check (instance is null or char_length(instance) <= 200),
  started_at timestamptz not null default now(),
  finished_at timestamptz,
  status text not null default 'running' check (status in ('running', 'ok', 'error')),
  duration_ms integer check (duration_ms is null or duration_ms >= 0),
  error_message text check (error_message is null or char_length(error_message) <= 2000)
);

create index if not exists idx_cron_runs_job_started on public.cron_runs (job_name, started_at desc);
create index if not exists idx_cron_runs_started on public.cron_runs (started_at desc);

comment on table public.cron_runs is
  'Scheduled job executions (Nest @TrackCronRun). Purged after 30 days by MaintenanceCron. service_role only.';

alter table public.cron_runs enable row level security;
drop policy if exists "deny cron_runs for clients" on public.cron_runs;
create policy "deny cron_runs for clients"
  on public.cron_runs for all
  using (false)
  with check (false);
revoke all on public.cron_runs from anon, authenticated;
grant select, insert, update, delete on public.cron_runs to service_role;
alter table public.cron_runs force row level security;

-- ---------------------------------------------------------------------------
-- 2. api_request_logs.sampled — 5xx responses are now always stored; rates use sampled rows only
-- ---------------------------------------------------------------------------
alter table public.api_request_logs
  add column if not exists sampled boolean not null default true;

comment on column public.api_request_logs.sampled is
  'true = stored by the random sample (AUDIT_API_SAMPLE_RATE); false = stored only because status >= 500.';

create index if not exists idx_api_request_logs_errors
  on public.api_request_logs (occurred_at desc)
  where status_code >= 500;

-- ---------------------------------------------------------------------------
-- 3. Supporting indexes for admin queries
-- ---------------------------------------------------------------------------
create index if not exists idx_credit_lots_dated
  on public.credit_lots (expires_at)
  where amount_remaining > 0 and expires_at is not null;
create index if not exists idx_job_promotions_ends on public.job_promotions (ends_at desc);
create index if not exists idx_company_ad_promotions_ends on public.company_ad_promotions (ends_at desc);
create index if not exists idx_job_email_alert_sent_jobs_sent on public.job_email_alert_sent_jobs (sent_at desc);
create index if not exists idx_storage_pending_uploads_status_created
  on public.storage_pending_uploads (status, created_at desc);

-- ---------------------------------------------------------------------------
-- 4. RPCs (service_role only)
-- ---------------------------------------------------------------------------

-- Latest run per job + 24h counts.
create or replace function public.admin_cron_overview()
returns table (
  job_name text,
  last_started_at timestamptz,
  last_finished_at timestamptz,
  last_status text,
  last_duration_ms integer,
  last_error text,
  last_ok_at timestamptz,
  runs_24h bigint,
  errors_24h bigint
)
language sql
stable
security definer
set search_path = public
as $$
  with latest as (
    select distinct on (r.job_name)
      r.job_name, r.started_at, r.finished_at, r.status, r.duration_ms, r.error_message
    from cron_runs r
    order by r.job_name, r.started_at desc
  )
  select
    l.job_name,
    l.started_at,
    l.finished_at,
    l.status,
    l.duration_ms,
    l.error_message,
    (select max(o.finished_at) from cron_runs o where o.job_name = l.job_name and o.status = 'ok'),
    (select count(*) from cron_runs c where c.job_name = l.job_name and c.started_at >= now() - interval '24 hours'),
    (select count(*) from cron_runs c where c.job_name = l.job_name and c.status = 'error' and c.started_at >= now() - interval '24 hours')
  from latest l
  order by l.job_name;
$$;

-- Route = path with UUIDs → :id and numeric segments → :n.
create or replace function public.admin_api_route(p_path text)
returns text
language sql
immutable
set search_path = public
as $$
  select regexp_replace(
    regexp_replace(
      split_part(coalesce(p_path, ''), '?', 1),
      '[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}',
      ':id',
      'g'
    ),
    '/[0-9]+(?=/|$)',
    '/:n',
    'g'
  );
$$;

-- Per-route stats. Rates and latency use sampled rows only; errors_5xx_logged counts every
-- stored 5xx (always persisted since this migration).
create or replace function public.admin_api_route_stats(
  p_from timestamptz,
  p_to timestamptz,
  p_limit integer default 100
)
returns table (
  method text,
  route text,
  sampled_requests bigint,
  errors_5xx_sampled bigint,
  errors_4xx_sampled bigint,
  errors_5xx_logged bigint,
  p50_ms double precision,
  p95_ms double precision,
  max_ms integer
)
language sql
stable
security definer
set search_path = public
as $$
  select
    l.method,
    admin_api_route(l.path) as route,
    count(*) filter (where l.sampled),
    count(*) filter (where l.sampled and l.status_code >= 500),
    count(*) filter (where l.sampled and l.status_code between 400 and 499),
    count(*) filter (where l.status_code >= 500),
    percentile_cont(0.5) within group (order by l.latency_ms) filter (where l.sampled),
    percentile_cont(0.95) within group (order by l.latency_ms) filter (where l.sampled),
    max(l.latency_ms) filter (where l.sampled)
  from api_request_logs l
  where l.occurred_at >= p_from and l.occurred_at <= p_to
  group by l.method, admin_api_route(l.path)
  order by count(*) filter (where l.status_code >= 500) desc,
           percentile_cont(0.95) within group (order by l.latency_ms) filter (where l.sampled) desc nulls last
  limit greatest(1, least(coalesce(p_limit, 100), 500));
$$;

create or replace function public.admin_api_daily(p_from timestamptz, p_to timestamptz)
returns table (
  day date,
  sampled_requests bigint,
  errors_5xx_sampled bigint,
  errors_4xx_sampled bigint,
  errors_5xx_logged bigint,
  p95_ms double precision
)
language sql
stable
security definer
set search_path = public
as $$
  select
    (l.occurred_at at time zone 'Europe/Bratislava')::date,
    count(*) filter (where l.sampled),
    count(*) filter (where l.sampled and l.status_code >= 500),
    count(*) filter (where l.sampled and l.status_code between 400 and 499),
    count(*) filter (where l.status_code >= 500),
    percentile_cont(0.95) within group (order by l.latency_ms) filter (where l.sampled)
  from api_request_logs l
  where l.occurred_at >= p_from and l.occurred_at <= p_to
  group by 1
  order by 1;
$$;

-- Outstanding credits. Credits no longer expire (expiry cron removed); lots granted earlier may
-- still carry expires_at. spend_credits skips such lots once the date passes, but nothing writes
-- an expiration ledger entry any more, so "past_dated" lots are credits a user sees in
-- profiles.credits yet cannot spend.
create or replace function public.admin_credit_balance_summary()
returns jsonb
language sql
stable
security definer
set search_path = public
as $$
  select jsonb_build_object(
    'outstanding_credits', coalesce(sum(amount_remaining) filter (where expires_at is null or expires_at > now()), 0),
    'outstanding_users', count(distinct user_id) filter (where expires_at is null or expires_at > now()),
    'dated_credits', coalesce(sum(amount_remaining) filter (where expires_at > now()), 0),
    'dated_30d_credits', coalesce(sum(amount_remaining) filter (where expires_at > now() and expires_at <= now() + interval '30 days'), 0),
    'past_dated_credits', coalesce(sum(amount_remaining) filter (where expires_at <= now()), 0),
    'past_dated_users', count(distinct user_id) filter (where expires_at <= now()),
    'by_source', (
      select coalesce(jsonb_object_agg(s.source, s.credits), '{}'::jsonb)
      from (
        select source, sum(amount_remaining) as credits
        from credit_lots
        where amount_remaining > 0 and (expires_at is null or expires_at > now())
        group by source
      ) s
    )
  )
  from credit_lots
  where amount_remaining > 0;
$$;

-- Users holding lots with an expires_at up to p_until (past dates included), soonest first.
create or replace function public.admin_credit_dated_users(
  p_until timestamptz,
  p_limit integer default 50,
  p_offset integer default 0
)
returns table (
  user_id uuid,
  credits_dated bigint,
  credits_past_dated bigint,
  lots bigint,
  next_date timestamptz,
  display_name text,
  company_name text,
  balance integer
)
language sql
stable
security definer
set search_path = public
as $$
  select
    l.user_id,
    sum(l.amount_remaining)::bigint,
    coalesce(sum(l.amount_remaining) filter (where l.expires_at <= now()), 0)::bigint,
    count(*)::bigint,
    min(l.expires_at),
    p.display_name,
    p.company_name,
    p.credits
  from credit_lots l
  join profiles p on p.id = l.user_id
  where l.amount_remaining > 0
    and l.expires_at is not null
    and l.expires_at <= p_until
  group by l.user_id, p.display_name, p.company_name, p.credits
  order by min(l.expires_at), sum(l.amount_remaining) desc
  limit greatest(1, least(coalesce(p_limit, 50), 200))
  offset greatest(0, coalesce(p_offset, 0));
$$;

create or replace function public.admin_promotions_summary(p_since timestamptz)
returns jsonb
language sql
stable
security definer
set search_path = public
as $$
  select jsonb_build_object(
    'jobs_active_by_kind', (
      select coalesce(jsonb_object_agg(kind, n), '{}'::jsonb)
      from (select kind, count(*) as n from job_promotions
            where starts_at <= now() and ends_at > now() group by kind) k
    ),
    'company_ads_active', (
      select count(*) from company_ad_promotions where starts_at <= now() and ends_at > now()
    ),
    'ending_3d', (
      (select count(*) from job_promotions where ends_at > now() and ends_at <= now() + interval '3 days')
      + (select count(*) from company_ad_promotions where ends_at > now() and ends_at <= now() + interval '3 days')
    ),
    'credits_spent_since', (
      coalesce((select sum(credits_spent) from job_promotions where created_at >= p_since), 0)
      + coalesce((select sum(credits_spent) from company_ad_promotions where created_at >= p_since), 0)
    ),
    'purchases_since', (
      (select count(*) from job_promotions where created_at >= p_since)
      + (select count(*) from company_ad_promotions where created_at >= p_since)
    )
  );
$$;

create or replace function public.admin_job_alert_stats(p_since timestamptz)
returns jsonb
language sql
stable
security definer
set search_path = public
as $$
  select jsonb_build_object(
    'active', (select count(*) from job_email_alerts where is_active),
    'inactive', (select count(*) from job_email_alerts where not is_active),
    'by_frequency', (
      select coalesce(jsonb_object_agg(frequency, n), '{}'::jsonb)
      from (select frequency, count(*) as n from job_email_alerts where is_active group by frequency) f
    ),
    'never_matched_14d', (
      select count(*) from job_email_alerts a
      where a.is_active and a.created_at < now() - interval '14 days'
        and not exists (select 1 from job_email_alert_sent_jobs s where s.alert_id = a.id)
    ),
    'jobs_sent_since', (select count(*) from job_email_alert_sent_jobs where sent_at >= p_since),
    'alerts_notified_since', (select count(distinct alert_id) from job_email_alert_sent_jobs where sent_at >= p_since),
    'saved_searches_notify', (select count(*) from saved_searches where notify_email)
  );
$$;

create or replace function public.admin_job_alert_daily(p_since timestamptz)
returns table (day date, jobs_sent bigint, alerts_notified bigint)
language sql
stable
security definer
set search_path = public
as $$
  select
    (s.sent_at at time zone 'Europe/Bratislava')::date,
    count(*),
    count(distinct s.alert_id)
  from job_email_alert_sent_jobs s
  where s.sent_at >= p_since
  group by 1
  order by 1;
$$;

-- Active alerts older than 14 days that never sent a single job (criteria nobody matches).
create or replace function public.admin_job_alerts_never_matched(p_limit integer default 50, p_offset integer default 0)
returns table (
  id uuid,
  user_id uuid,
  name text,
  keywords text,
  location text,
  categories text[],
  frequency text,
  created_at timestamptz
)
language sql
stable
security definer
set search_path = public
as $$
  select a.id, a.user_id, a.name, a.keywords, a.location, a.categories, a.frequency, a.created_at
  from job_email_alerts a
  where a.is_active and a.created_at < now() - interval '14 days'
    and not exists (select 1 from job_email_alert_sent_jobs s where s.alert_id = a.id)
  order by a.created_at
  limit greatest(1, least(coalesce(p_limit, 50), 200))
  offset greatest(0, coalesce(p_offset, 0));
$$;

revoke all on function public.admin_cron_overview() from public;
revoke all on function public.admin_api_route(text) from public;
revoke all on function public.admin_api_route_stats(timestamptz, timestamptz, integer) from public;
revoke all on function public.admin_api_daily(timestamptz, timestamptz) from public;
revoke all on function public.admin_credit_balance_summary() from public;
revoke all on function public.admin_credit_dated_users(timestamptz, integer, integer) from public;
revoke all on function public.admin_promotions_summary(timestamptz) from public;
revoke all on function public.admin_job_alert_stats(timestamptz) from public;
revoke all on function public.admin_job_alert_daily(timestamptz) from public;
revoke all on function public.admin_job_alerts_never_matched(integer, integer) from public;

grant execute on function public.admin_cron_overview() to service_role;
grant execute on function public.admin_api_route(text) to service_role;
grant execute on function public.admin_api_route_stats(timestamptz, timestamptz, integer) to service_role;
grant execute on function public.admin_api_daily(timestamptz, timestamptz) to service_role;
grant execute on function public.admin_credit_balance_summary() to service_role;
grant execute on function public.admin_credit_dated_users(timestamptz, integer, integer) to service_role;
grant execute on function public.admin_promotions_summary(timestamptz) to service_role;
grant execute on function public.admin_job_alert_stats(timestamptz) to service_role;
grant execute on function public.admin_job_alert_daily(timestamptz) to service_role;
grant execute on function public.admin_job_alerts_never_matched(integer, integer) to service_role;
