-- Admin desktop: track which published job offers were shared to the JOBBIE Facebook page.
-- One row per job offer (present = posted). Written only by the admin app (service_role).

create table if not exists public.job_offer_facebook_posts (
  job_offer_id uuid primary key references public.job_offers (id) on delete cascade,
  posted_at timestamptz not null default now(),
  posted_by uuid references public.profiles (id) on delete set null,
  post_url text check (post_url is null or (char_length(post_url) <= 500 and post_url ~* '^https://')),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create index if not exists idx_job_offer_facebook_posts_posted_at
  on public.job_offer_facebook_posts (posted_at desc);

comment on table public.job_offer_facebook_posts is
  'Job offers already posted to Facebook (admin desktop export / marking). service_role only.';

alter table public.job_offer_facebook_posts enable row level security;

drop policy if exists "deny job_offer_facebook_posts for clients" on public.job_offer_facebook_posts;
create policy "deny job_offer_facebook_posts for clients"
  on public.job_offer_facebook_posts for all
  using (false)
  with check (false);

revoke all on public.job_offer_facebook_posts from anon, authenticated;
grant select, insert, update, delete on public.job_offer_facebook_posts to service_role;

alter table public.job_offer_facebook_posts force row level security;
