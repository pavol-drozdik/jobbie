-- Supabase grants EXECUTE on new public functions to anon and authenticated by default, so these
-- SECURITY DEFINER functions could be called with the public API key (`revoke ... from public`
-- does not remove those grants). Only the API and the admin app call them, with the service role.

do $$
declare
  fn regprocedure;
begin
  for fn in
    select p.oid::regprocedure
    from pg_proc p
    join pg_namespace n on n.oid = p.pronamespace
    where n.nspname = 'public'
      and p.proname in (
        'admin_api_daily',
        'admin_api_route_stats',
        'admin_credit_balance_summary',
        'admin_credit_dated_users',
        'admin_cron_overview',
        'admin_job_alert_daily',
        'admin_job_alert_stats',
        'admin_job_alerts_never_matched',
        'admin_promotions_summary',
        'claim_promo_campaign_redemption',
        'claim_registration_promo_redemption',
        'release_promo_campaign_redemption'
      )
  loop
    execute format('revoke execute on function %s from public, anon, authenticated', fn);
    execute format('grant execute on function %s to service_role', fn);
  end loop;
end;
$$;
