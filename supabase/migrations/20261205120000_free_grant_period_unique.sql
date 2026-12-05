-- Free-plan monthly grants (ref_type = 'subscription_period') had no DB-level idempotency:
-- grant_credits only dedupes on payment_intent_id / stripe_invoice_id. A concurrent cron run
-- and on-demand ensureFreePlanCreditsForCurrentMonth could both grant the same month.
-- This partial unique index makes the second grant fail with unique_violation, which
-- SubscriptionCreditsService treats as "already granted".
--
-- Guarded: if historical duplicates exist the index is skipped (with a NOTICE) so the
-- deploy does not fail; clean duplicates up via the operations runbook, then re-run.

do $$
begin
  if exists (
    select 1
    from public.credit_ledger
    where ref_type = 'subscription_period'
      and delta > 0
    group by user_id, ref_id
    having count(*) > 1
  ) then
    raise notice 'uq_credit_ledger_free_period_grant skipped: duplicate subscription_period grants exist';
  else
    create unique index if not exists uq_credit_ledger_free_period_grant
      on public.credit_ledger (user_id, ref_id)
      where ref_type = 'subscription_period'
        and delta > 0;
  end if;
end;
$$;
