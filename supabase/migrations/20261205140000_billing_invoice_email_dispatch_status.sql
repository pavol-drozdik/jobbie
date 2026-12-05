-- Invoice email dispatch: distinguish "claimed, sending" from "sent".
-- Before this, the row was inserted before the PDF fetch + SMTP send and never marked
-- sent; a crash/hang in between left a claim that blocked the faktúra email forever.
-- Existing rows were all successful sends (failures deleted their claim) → 'sent'.

alter table public.billing_invoice_email_dispatches
  add column if not exists status text not null default 'sent',
  add column if not exists claimed_at timestamptz not null default now();

alter table public.billing_invoice_email_dispatches
  drop constraint if exists billing_invoice_email_dispatches_status_check;
alter table public.billing_invoice_email_dispatches
  add constraint billing_invoice_email_dispatches_status_check
  check (status in ('sending', 'sent'));

comment on column public.billing_invoice_email_dispatches.status is
  'sending = claimed by a worker (stale after 15 min → may be re-claimed); sent = delivered to SMTP.';

grant update on public.billing_invoice_email_dispatches to service_role;
