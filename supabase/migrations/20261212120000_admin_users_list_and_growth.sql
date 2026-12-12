-- Admin desktop: paged user list (profiles + auth.users) and registered-user totals for
-- the signup-growth view. service_role only; both functions are read-only.

-- Keyset pagination for the admin user list (newest first, deleted profiles excluded).
create index if not exists idx_profiles_created_at_id
  on public.profiles (created_at desc, id desc)
  where not is_deleted;

-- ---------------------------------------------------------------------------
-- admin_users_list
--   p_q              optional: UUID (exact) or substring of e-mail / display name / company name
--   p_role           optional: 'company' | 'individual'
--   p_status         optional: 'active' | 'suspended' | 'closed'
--   p_limit          page size, clamped to 1..100 (default 25)
--   p_before_*       keyset cursor: only rows strictly older than (created_at, id)
-- Returns { total, has_more, items[] }; total counts all rows matching the filters.
-- ---------------------------------------------------------------------------
create or replace function public.admin_users_list(
  p_q text default null,
  p_role text default null,
  p_status text default null,
  p_limit int default 25,
  p_before_created timestamptz default null,
  p_before_id uuid default null
)
returns jsonb
language sql
stable
security definer
set search_path = public
as $$
  with params as (
    select
      nullif(btrim(p_q), '') as q,
      '%' || replace(replace(replace(coalesce(btrim(p_q), ''), '\', '\\'), '%', '\%'), '_', '\_') || '%' as pat,
      least(greatest(coalesce(p_limit, 25), 1), 100) as lim
  ),
  filtered as (
    select
      p.id,
      p.created_at,
      p.display_name,
      p.company_name,
      p.role,
      p.app_role,
      p.account_status,
      u.email,
      u.last_sign_in_at
    from public.profiles p
    left join auth.users u on u.id = p.id
    cross join params
    where not p.is_deleted
      and (p_role is null or p.role = p_role)
      and (p_status is null or p.account_status = p_status)
      and (
        params.q is null
        or p.id::text = lower(params.q)
        or u.email ilike params.pat
        or p.display_name ilike params.pat
        or p.company_name ilike params.pat
      )
  ),
  page as (
    select f.*
    from filtered f
    where p_before_created is null
       or p_before_id is null
       or (f.created_at, f.id) < (p_before_created, p_before_id)
    order by f.created_at desc, f.id desc
    limit (select lim from params) + 1
  )
  select jsonb_build_object(
    'total', (select count(*) from filtered),
    'has_more', (select count(*) from page) > (select lim from params),
    'items', coalesce(
      (
        select jsonb_agg(to_jsonb(x) order by x.created_at desc, x.id desc)
        from (
          select * from page
          order by created_at desc, id desc
          limit (select lim from params)
        ) x
      ),
      '[]'::jsonb
    )
  );
$$;

-- ---------------------------------------------------------------------------
-- admin_analytics_users_breakdown: same five keys as before + registered totals.
-- ---------------------------------------------------------------------------
create or replace function public.admin_analytics_users_breakdown(
  p_from timestamptz,
  p_to timestamptz
)
returns jsonb
language sql
stable
security definer
set search_path = public
as $$
  select jsonb_build_object(
    'signups_company',
      (select count(*)::bigint from profiles p
       where p.created_at >= p_from and p.created_at <= p_to
         and not p.is_deleted and p.role = 'company'),
    'signups_individual',
      (select count(*)::bigint from profiles p
       where p.created_at >= p_from and p.created_at <= p_to
         and not p.is_deleted and p.role = 'individual'),
    'active_users_distinct',
      (select count(distinct l.user_id)::bigint from api_request_logs l
       where l.occurred_at >= p_from and l.occurred_at <= p_to
         and l.user_id is not null),
    'suspended_accounts_now',
      (select count(*)::bigint from profiles p
       where p.account_status = 'suspended' and not p.is_deleted),
    'closed_accounts_now',
      (select count(*)::bigint from profiles p
       where p.account_status = 'closed' and not p.is_deleted),
    'total_registered_now',
      (select count(*)::bigint from profiles p where not p.is_deleted),
    'total_company_now',
      (select count(*)::bigint from profiles p
       where not p.is_deleted and p.role = 'company'),
    'total_individual_now',
      (select count(*)::bigint from profiles p
       where not p.is_deleted and p.role = 'individual'),
    'registered_before_period',
      (select count(*)::bigint from profiles p
       where not p.is_deleted and p.created_at < p_from)
  );
$$;

-- Supabase default privileges grant new functions to anon/authenticated directly, so
-- revoking from public alone is not enough (these return e-mails).
revoke all on function public.admin_users_list(text, text, text, int, timestamptz, uuid) from public, anon, authenticated;
grant execute on function public.admin_users_list(text, text, text, int, timestamptz, uuid) to service_role;

revoke all on function public.admin_analytics_users_breakdown(timestamptz, timestamptz) from public, anon, authenticated;
grant execute on function public.admin_analytics_users_breakdown(timestamptz, timestamptz) to service_role;
