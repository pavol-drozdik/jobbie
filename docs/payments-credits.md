# Payments and credits



JOBBIE uses a **credit economy**: users buy credit packs or receive credits from subscriptions, then spend credits to publish, renew, promote listings, and use employer CV features. Stripe handles payments; Postgres RPCs maintain the ledger.



Cursor rule: [`.cursor/rules/security-billing.mdc`](../.cursor/rules/security-billing.mdc).



## Source of truth



| Concern | Source |

|---------|--------|

| Pack & plan **prices** (Stripe) | Postgres `credit_packs`, `subscription_plans` + `stripe_price_id` |

| Pack/plan **marketing specs** (dev alignment) | [`billing.config.ts`](../backend-ts/src/billing/billing.config.ts) — `CREDIT_PACKAGES`, `SUBSCRIPTION_PLAN_SPECS` |

| **Spend costs** (actions) | `CREDIT_COSTS` in `billing.config.ts` only |

| Public catalog API | `GET /api/billing/config` via [`BillingCatalogService`](../backend-ts/src/billing/billing-catalog.service.ts) |



Do not trust client-sent credit amounts or arbitrary Stripe price IDs at checkout.



## Credit packages (`credit_packs`)



Seeded slugs (align with `CREDIT_PACKAGES` in config):



| Slug | Credits (config) | Price (config) |

|------|------------------|----------------|

| `starter` | 5 | €5.00 |

| `popular` | 12 | €10.00 |

| `value` | 30 | €20.00 |

| `firmy` | 75 | €45.00 |



The legacy `agentura` pack is deactivated in DB (`active = false`). Stripe Price IDs are set per environment in the database — **TODO: verify** all rows have `stripe_price_id` in production.



## Subscription plans (`subscription_plans`)



| Slug | Monthly price (config) | Monthly credits | Max active offers |

|------|------------------------|-----------------|-------------------|

| `zadarmo` | €0 | 5 | 1 |

| `start` | €4.99 | 10 | 3 |

| `plus` | €9.99 | 25 | 6 |

| `pro` | €19.99 | 60 | 15 |



Credits do not expire — subscription grants, free-plan monthly grants, and purchased packs all persist until spent.



Legacy slug mapping: `basic`→`start`, `standard`→`plus`, `premium`→`pro`. The `agentura` plan is hidden from public catalog (`active = false`); existing subscribers keep unlimited CV quotas via [`CvDatabaseQuotaService`](../backend-ts/src/billing/cv-database-quota.service.ts).



## CV database quotas (`subscription_plans` + `employer_cv_monthly_usage`)



| Plan | Included / month (unlock · contact · CV view/PDF) | After quota |

|------|-------------------------------------------|-------------|

| `zadarmo` | 10 · 5 · 5 | Rejected (`403`) — upgrade or wait for next month |

| `start` | 50 · 25 · 25 | Rejected (`403`) |

| `plus` | 75 · 50 · 50 | Rejected (`403`) |

| `pro` | Unlimited (`null` in DB) | — |



Enforced in [`CvDatabaseQuotaService`](../backend-ts/src/billing/cv-database-quota.service.ts) on unlock, open-chat (contact), and CV database **detail view** + **PDF** (`GET /api/employer/cv-database/:cvId` and `…/pdf`) — one quota unit per distinct CV per calendar month (`employer_cv_monthly_pdf_access`). Applicant CV PDF (`GET /api/employer/applications/:applicationId/cv/pdf`, bulk ZIP) does **not** consume this quota. Over-quota actions do **not** spend credits.



## Credit usage costs (`CREDIT_COSTS`)



### Plan-tier costs (enforced)

Source: [`plan-tier-credit-costs.ts`](../backend-ts/src/billing/plan-tier-credit-costs.ts). Exposed on `GET /api/billing/config` as `planTierCreditCosts`. Job publish/renew and `top_category` promotion use `CreditsService.spendForPlanTier`; **0 credits** skips `spend_credits` (Plus/Pro urgent publish, Pro top listing).

| Action | Zadarmo | Štart | Plus | Pro |
|--------|---------|-------|------|-----|
| Job publish | 3 | 3 | 3 | 3 |
| Service ad (Profesionáli) / month | 3 | 3 | 3 | 3 |
| Urgent job publish | 2 | 2 | 0 | 0 |
| Topovanie (`top_category`, 7 dní) | 10 | 10 | 5 | 0 |

Service profile multi-month publish: `publishCostCredits(months)` = 3 × months (max 12) on all tiers.

**Edit vs first publish (PWA UX):** Wizards show credits needed for *this save* only — live job/company ad + newly enabled topovanie = top tier cost; draft/first publish + top = publish + top. Backend already skipped republish charges on live edits; the fix aligns display and client pre-checks.

### Flat `CREDIT_COSTS` (other promote types)

From [`billing.config.ts`](../backend-ts/src/billing/billing.config.ts) — fallback when not plan-tier:

| Key | Cost |
|-----|------|
| `publishJob30Days` | 3 (tier overrides publish/renew) |
| `publishUrgentJob30Days` | 3 (tier overrides urgent publish) |
| `renewJob30Days` | 3 |
| `renewUrgentJob30Days` | 3 |
| `publishServiceProfile30Days` | 3 |
| `renewServiceProfile30Days` | 3 |
| `urgentBadge7Days` | 2 |
| `highlightedCard7Days` | 3 |
| `topOfCategory7Days` | 6 (tier override for `top_category` only) |
| `homepageFeatured7Days` | 8 |



Removed from product (no longer in `CREDIT_COSTS` or public catalog): banner placements, email marketing spends, bulk CV contact.



## Credit ledger model



```mermaid

flowchart LR

  grant[grant_credits] --> lots[credit_lots]

  lots --> balance[profiles.credits]

  spend[spend_credits] --> ledger[credit_ledger]

  spend --> lots

  reverse[reverse_spend_for_ref] --> grant

```



- **FIFO** spend from lots (`expires_at` nulls last, then `created_at` ascending). Legacy lots may still carry `expires_at`: `spend_credits` / `grant_credits` **skip** such a lot once the date passes and recompute `profiles.credits` without it — with no `credit_expiration` ledger row, because the expiry cron was removed. Admin desktop → **Kredity** lists these past-dated lots.

- **Idempotent** spend per `(user_id, ref_type, ref_id)`.

- **Fulfillment:** `stripe_credit_fulfillments` PK before `grant_credits`.



Details: [database.md](./database.md#credit-ledger-rpcs).



## Promo campaigns

Unified promo campaigns in Postgres (`promo_campaigns`, `promo_campaign_redemptions`). Default seed after migration: code **`LAUNCH20`**, **20** free credits, **50** max redemptions, **`enabled = false`** until turned on in admin.

Each campaign defines one reward type:

| `reward_type` | Effect |
|---------------|--------|
| `free_credits` | `CreditsService.grant` on signup or first publish |
| `credit_pack_discount` | Reduced PaymentIntent amount at credit checkout |
| `subscription_discount` | Stripe Coupon on `subscriptions.create` (`once`, `forever`, or `repeating` with `duration_in_months`) |

Eligibility flags combine with **AND**: `require_new_account` (+ `new_account_max_hours`), `require_first_publish` (at least one non-draft job or company ad), `require_no_published_offer` (checkout discounts only — user must have **no** published job or company ad), `require_promo_code`. One active redemption per user per campaign (partial unique index excludes `cancelled` rows so checkout abandon can retry); cap via RPC `claim_promo_campaign_redemption` (`FOR UPDATE`).

| API | Auth | Purpose |
|-----|------|---------|
| `GET /api/promotions/active` | Public | `{ active, registration, credit_checkout, subscription_checkout, registration_pool_mode? }` — pool-aware availability |
| `POST /api/promotions/validate` | Optional session | `{ valid, preview?, reasons? }` — checkout preview (`percent_off`, `amount_off_cents`, `duration_label` for subscriptions); `reasons` whitelisted only (no cap leakage) |
| `POST /api/promotions/redeem` | Session | Free-credit claim for `signup` / `first_publish` contexts |

Credit checkout: optional `promo_code` on `POST /api/payments/create-payment-intent-credits` (requires `pack_slug`); PI amount discounted server-side and stored in PI metadata `promo_discounted_amount_cents`; fulfillment checks the PI amount against that value **and** that the redemption belongs to the paying user. The redemption is claimed only after billing checks pass and is released if PI creation fails; it is completed on fulfillment (including a resumed fulfillment).

Subscription checkout: optional `promo_code` on `POST /api/payments/create-payment-intent-subscription` (requires `plan_slug`); the coupon is resolved before the claim and before the old subscription is cancelled; the claim is released if subscription creation fails and completed on `customer.subscription.created/updated` (active/trialing).

Stale `pending` redemptions are released only when Stripe confirms the checkout was abandoned (PI canceled / `requires_payment_method`, subscription `incomplete_expired` / canceled, or object missing); succeeded payments are completed instead, unknown states are left alone. Admin edits re-create the Stripe coupon only when discount fields change; the new coupon is saved before the old one is deleted. `POST /api/promotions/validate` previews against the Stripe price that checkout charges.

Credit fulfillment is resumable: a claimed-but-incomplete `stripe_credit_fulfillments` row is retried (ledger checked by `payment_intent_id` or `ref_type/ref_id`) instead of being treated as done. Webhooks look at the PI once; `confirm-credits` polls briefly (4×750 ms) and is throttled to 20/min.

Free-plan monthly grants are idempotent in the DB (partial unique index `uq_credit_ledger_free_period_grant`); `GET /profiles/me` memoizes the check per user-month in-process, `activate-free-plan` bypasses the memo.

First publish: after job/ad activate, `PromoCampaignService.tryAutoGrantOnFirstPublish` auto-grants eligible `free_credits` campaigns.

**Where users enter codes:** free-credit campaigns collect the promo code at **registration** (stored in auth metadata for first-publish rewards); discount campaigns collect the code at **credit or subscription checkout** only. PWA shows each input only when the matching `GET /api/promotions/active` flag is true.

**Admin (desktop):** `jobbie-admin` → **Promo kódy** — `GET/POST/PATCH /admin/promo-campaigns`, `GET …/catalog`, `POST …/simulate` (`billing` scope, recent login on mutations).

**Campaign builder (Phase 1+2):** preset templates (signup credits, first-listing bonus, pack sale, new-user subscription), live **Súhrn kampane** sidebar with eligibility warnings, list row chips (reward / code location / timing), **Duplikovať** to prefilled create form, and **Simulátor** — `POST /admin/promo-campaigns/simulate` with draft or saved campaign + scenario (`context`, `code`, `account_age_hours`, `has_published`, optional `pack_slug` / `plan_slug`). Simulator logic mirrors `PromoCampaignService` eligibility in `admin-promo-campaign.simulate.ts` (no main API hop for unsaved drafts).

**Campaign builder (Phase 3 + ops):** additional campaign fields — `eligible_profile_role` (`both` / `company` / `individual`), `require_no_prior_subscription` (subscription checkout), `discount_kind` (`percent` | `amount_off`) with `reward_amount_cents` for fixed credit-pack or subscription discounts. Admin: **Archivovať** / **Obnoviť** (`archived_at`, excluded from public redemption), **Uplatnenia** list per campaign (`GET /admin/promo-campaigns/:id/redemptions`), `GET /admin/promo-campaigns?include_archived=1`.

**Campaign builder (Phase 4):** `subscription_discount_duration: repeating` with `subscription_discount_duration_months` (1–36) synced to Stripe coupons (`duration_in_months`). **Unique code pools** (`code_mode: unique_pool`): `promo_campaign_codes` table; campaign `code` is admin label only; users redeem generated pool codes. RPC `claim_promo_campaign_redemption` accepts optional `p_pool_code_id`, rejects archived campaigns. Admin pool ops: `POST /admin/promo-campaigns/:id/codes/generate`, `GET …/codes`, `GET …/codes/export` (CSV: code, status, redeemed_at). Simulator: `pool_code_available` scenario flag; reason codes `pool_code_invalid`, `pool_code_exhausted`.

**Campaign builder (Phase 5):** **Abandoned checkout release** — RPC `release_promo_campaign_redemption` cancels `pending` redemptions (Stripe `payment_intent.canceled` + hourly stale-pending cron); pool codes revert to `available`. **`require_no_published_offer`** for credit/subscription checkout. **Validate** returns safe `reasons[]` (e.g. `prior_published_offer`, `pack_not_eligible` — never `exhausted` with counts). **PWA:** `?promo=CODE` on registration and `/platba`; amount-off badge and subscription preview with `duration_label`; pool registration hint when `registration_pool_mode`. **Admin:** `PATCH …/codes/:codeId` disable/enable pool rows; list `pool_available` / `pool_redeemed`; redemptions show `pool_code`; archive deletes Stripe coupon; pool CSV export audited.



## Purchase flow (one-off credits)



1. Client requests checkout — server creates a standalone PaymentIntent (`createPaymentIntentCredits`); SK faktúra is **not** created yet.

2. User pays in Stripe (`/platba` Payment Element).

3. `payment_intent.succeeded` webhook (or `confirm-credits`) — verify signature; claim `stripe_webhook_events`.

4. Insert `stripe_credit_fulfillments` (`payment_intent_id`).

5. `grant_credits` RPC (`source = purchase`).

6. Create finalized Stripe Invoice and mark **paid** (`attachPayment` / `paid_out_of_band`) with SK custom fields; `ensureCreditPaymentInvoice` then sends faktúra email via SMTP ([stripe-invoice-emails.md](./stripe-invoice-emails.md), [email-smtp.md](./email-smtp.md)). Stripe card receipt (`receipt_email`) is separate.

7. On duplicate webhook (`23505`), verify ledger row exists before returning success; retry invoice creation if needed.

8. In-app notification only for successful credit fulfillment — no SMTP email or push (`omitExternalChannels` on `payment_received`).



Implementation: [`stripe.service.ts`](../backend-ts/src/payments/stripe.service.ts) — `fulfillCreditsIfNeeded`, `validateCreditPackForPaymentIntent` (when `metadata.price_id` is set, PI amount is validated against live Stripe Price `unit_amount`, not Postgres catalog alone).



**Never** grant credits from PWA payment success callbacks.



## Activity-role purchase policy

Credits, subscriptions, and the credit wallet require **`customer_role` or `provider_role`** on `profiles` (alone or combined with `worker_role`). Users with **only** `worker_role` cannot open the wallet, view balance via billing APIs, or complete checkout — regardless of `profiles.role` (`company` vs `individual`).

| Layer | Enforcement |
|-------|-------------|
| PWA | `canPurchaseBilling()` / `billing-access` middleware; wallet UI hidden in profile and settings |
| API | `BillingPurchaseAuthorizationService.assertBillingPurchaseAccessForUser` on `GET/PATCH /api/billing/account`, ledger, payments, `GET /api/plans/me`, promo redeem |

Public catalog (`GET /api/billing/config`, `GET /api/plans`, `GET /api/payments/credit-packs`) and `/cennik` remain readable without billing access.

## SK-only purchase policy

Credits and paid subscriptions on `/platba` are available only to buyers with a **Slovak billing address**. This is a **payment restriction**, not a platform ban — users abroad can still browse jobs, CVs, and listings; only checkout is blocked for non-SK billing.

| Buyer type | Requirements |
|------------|----------------|
| **Firma** (`purchaser_type: company`) | `profiles.role === 'company'` only. `address_country: SK`, street + city + postal code; valid 8-digit IČO verified via [`SkRpoLookupService`](../backend-ts/src/registry/sk-rpo-lookup.service.ts) (RPO active subject). Optional DIČ / IČ DPH per existing checkout. |
| **Fyzická osoba** (`purchaser_type: individual`) | `profiles.role === 'individual'` only. SK billing address fields + `billing_attestation_sk_residence: true` (checkbox on PWA). No IČO. |

PWA `/platba` does not offer a buyer-type toggle — `purchaser_type` is derived from account registration type. Server guard: [`validatePurchaserTypeForAccountRole`](../backend-ts/src/payments/sk-billing-eligibility.ts) + [`assertSkBillingEligible`](../backend-ts/src/payments/sk-billing-eligibility.ts).

**Out of scope:** eFaktúra / Peppol, IP-based blocks (audit-only logging optional), blocking non-SK users from catalog features.

## Subscription plan changes (free vs paid)

| Action | API | UI |
|--------|-----|-----|
| Buy paid plan / credits | `POST /api/payments/create-payment-intent-subscription` or `create-payment-intent-credits` | `/platba` |
| Switch to free plan (`zadarmo`) | `POST /api/payments/activate-free-plan` | `/cennik` (downgrade confirm) |

Legacy hosted Checkout, per-job Stripe checkout, and `GET /api/payments/config` were removed from the public API. Paid checkout uses `/platba` (Payment Element) only.



## Subscription flow (Stripe Billing)

Paid plans use **native Stripe [Subscriptions](https://docs.stripe.com/billing/subscriptions/overview)** — not a custom recurring charge loop. JOBBIE stores entitlements in Postgres (`user_subscriptions`, credits, limits); Stripe owns billing, invoices, renewals, and dunning.

| Concern | Stripe object | JOBBIE |
|---------|---------------|--------|
| Recurring billing | `Subscription` + recurring `Price` (`interval: month`) | `subscription_plans.stripe_price_id` |
| First payment on `/platba` | `subscriptions.create` → `latest_invoice.payment_intent` | [`createSubscriptionPaymentIntent`](../backend-ts/src/payments/stripe.service.ts) |
| Free plan downgrade | `POST /api/payments/activate-free-plan` | [`activateFreeSubscriptionPlan`](../backend-ts/src/payments/stripe.service.ts) |
| Access / credits | `invoice.paid` (`subscription_create` / `subscription_cycle`) | [`SubscriptionCreditsService`](../backend-ts/src/payments/subscription-credits.service.ts) |
| User cancel | `subscriptions.update({ cancel_at_period_end: true })` | `POST /api/payments/cancel-subscription` with required `reason_code` (+ optional `reason_detail` for `other`) → [`cancelUserSubscriptionAtPeriodEnd`](../backend-ts/src/payments/stripe.service.ts); audit `subscription.canceled_by_user`; Stripe metadata `cancel_reason_code` |
| Resume cancel | `subscriptions.update({ cancel_at_period_end: false })` | `POST /api/payments/resume-subscription` → [`resumeUserSubscription`](../backend-ts/src/payments/stripe.service.ts); audit `subscription.resumed_by_user` |
| Update card | SetupIntent + default PM on Customer/Subscription | `GET/POST /api/payments/payment-method*` → [`setDefaultPaymentMethodFromSetupIntent`](../backend-ts/src/payments/stripe.service.ts); audit `billing.payment_method_updated` |
| Plan switch / checkout | `subscriptions.cancel` (immediate) | [`cancelUserSubscriptionImmediately`](../backend-ts/src/payments/stripe.service.ts) before new subscription |
| DB sync | `customer.subscription.created/updated/deleted` | [`payments.controller.ts`](../backend-ts/src/payments/payments.controller.ts) webhook |

**`/platba` (primary):** `payment_behavior: 'default_incomplete'` per [Stripe’s recommended flow](https://docs.stripe.com/billing/subscriptions/overview#create-the-subscription) — subscription starts `incomplete`, Payment Element confirms the first invoice’s PaymentIntent (or `pending_setup_intent` during a trial), then status becomes `active` / `trialing` and Stripe sends recurring invoices automatically. On `subscriptions.create`, expand only `latest_invoice` and `pending_setup_intent` (Stripe allows max **4** expand levels from the root object — do not use `latest_invoice.payments.data.payment.payment_intent`). [`resolveSubscriptionPaymentClientSecret`](../backend-ts/src/payments/stripe.service.ts) follow-up: `invoices.retrieve` with payment expand, `confirmation_secret`, `paymentIntents.retrieve`, or `setupIntents.retrieve` when expanded objects omit `client_secret` (common on trial checkout).

**Free trial (Stripe-controlled):** on each subscription **Price** in Stripe, add metadata `trial_period_days` = `30` (or `jobbie_trial_days`). Avoid the Dashboard “trial on Price” catalog field (Stripe discourages it). To **disable**, remove that metadata. Optional dev fallback: `SUBSCRIPTION_TRIAL_FALLBACK_PERIOD_DAYS` when Prices have no trial yet. JOBBIE applies the trial only for **first-time** paid subscribers (`profiles.subscription_trial_used_at` + no meaningful Stripe subscription history — abandoned `canceled` incomplete checkouts without a paid invoice do not count). Catalog: `GET /api/billing/config` → `subscriptionTrial` + per-plan `trialPeriodDays`; `GET /api/plans` → `trial_period_days`; PWA `/cennik` shows badge when either field is &gt; 0. Checkout `/platba`: trial UI and deferred Elements mode are **frozen on page load** from `GET /api/payments/subscription-checkout-preview?plan_id=` (`resolveSubscriptionTrialDays` — same as create-intent); create-intent must not mutate that state mid-pay. Do not use catalog global trial fallback for checkout mount mode. Never `elements.update()` a PaymentIntent onto deferred-setup Elements — remount with `client_secret` and re-enter card instead (avoids Stripe `setup_future_usage: off_session` vs `null`). Credits checkout keeps deferred `payment` + `elements.update` for matching PaymentIntents.

**Credits (contrast):** one-time packs use a standalone **PaymentIntent** at checkout; the SK faktúra is issued only after success (`paid_out_of_band`), not a Subscription — see [Purchase flow (one-off credits)](#purchase-flow-one-off-credits).

1. User pays → Stripe `Subscription` becomes `active` or `trialing`; `user_subscriptions` updated via webhook.
2. **`invoice.paid`** → monthly credits granted (idempotent via `subscription_period_credit_grants` / `stripe_invoice_id`). In-app notification only — no SMTP email or push for monthly grant events.
3. **Free plan (`zadarmo`)** → no Stripe Subscription; cron `subscription-monthly-credits.cron.ts` (`15 6 1 * *`) grants credits (in-app notification only).

In-app billing (Fakturácia): payment method via SetupIntent (`GET/POST /api/payments/payment-method*`), resume cancel (`POST /api/payments/resume-subscription`), invoice list (`GET /api/payments/invoices` — paid invoices only; open/unpaid invoices are not shown), invoice detail (`GET /api/payments/invoices/:invoiceId` — only accessible for paid invoices; returns 404 for open/unpaid). Seller block on detail: `invoice_supplier` from `GET /api/billing/config` (`BILLING_SUPPLIER_*` env). PWA: `/nastavenia/fakturacia/[invoiceId]` shows legal DPH footer. Plan changes: `/cennik` + `/platba`. [`payments.controller.ts`](../backend-ts/src/payments/payments.controller.ts).



## Active offer limits



[`SubscriptionLimitsService`](../backend-ts/src/billing/subscription-limits.service.ts) checks active **job offers** + **company ads** against `subscription_plans.max_active_jobs` before publish.



Called from publish paths in `JobsService` / `CompanyAdsService` (`assertCanPublish` pattern).



## Where credits are deducted



| Action | Service / module | Ref pattern |

|--------|------------------|-------------|

| Publish / renew job | `jobs/` | `refType` + job id |

| Publish / renew company ad | `company-ads/` | ad id |

| Job promotions | `jobs/` `promote` | `jobId:kind` |



CV database unlock / contact / PDF use monthly plan quotas only ([`CvDatabaseQuotaService`](../backend-ts/src/billing/cv-database-quota.service.ts)), not `spend_credits`.



All other spends via [`CreditsService.spendByKey` / `spendAmount`](../backend-ts/src/billing/credits.service.ts).



## Publish order (safe pattern)



1. Draft exists.

2. `assertCanPublish` (limits + validation).

3. `spend_credits`.

4. Activate / update status.

5. If step 4 fails → `reverseSpendByRef`.



## Refund and rollback



| Scenario | Mechanism |

|----------|-----------|

| Failed activate after spend | `reverse_spend_for_ref` |

| Stripe refund | `revoke_credits_for_payment_refund` RPC |

| Duplicate webhook | Idempotent fulfillment + ledger check |



## Webhook requirements



Configure Stripe to send at minimum: `checkout.session.completed`, `payment_intent.succeeded`, subscription lifecycle events, `invoice.paid`, `invoice.payment_failed`, `invoice.payment_action_required`, `charge.refunded`, dispute events — see [`backend-ts/.env.example`](../backend-ts/.env.example).



## Stripe catalog setup (per environment)

Migrations seed `credit_packs` and `subscription_plans` **without** Stripe Price IDs. Checkout requires `price_...` values in Postgres (preferred) or backend env fallbacks for subscriptions / empty credit catalog.

### 1. Stripe Dashboard (test mode first)

Create **Products** and **Prices** (do not set `payment_method_types` on Checkout or PaymentIntents — use dynamic payment methods).

| DB slug | Stripe Price type | Amount (must match DB) |
|---------|-------------------|-------------------------|
| `starter`, `popular`, `value`, `firmy` | One-time EUR | 500 / 1000 / 2000 / 4500 cents |
| `start`, `plus`, `pro` | Recurring monthly EUR | 499 / 999 / 1999 cents |

### 2. Link Price IDs in Supabase

- **Production (live):** run [`supabase/scripts/stripe-live-catalog-price-ids.sql`](../supabase/scripts/stripe-live-catalog-price-ids.sql) (Price IDs from Stripe MCP audit; also in `LIVE_*` in [`stripe-catalog-prices.ts`](../backend-ts/src/payments/stripe-catalog-prices.ts)).
- **Local / custom:** copy [`supabase/scripts/stripe-catalog-price-ids.sql.template`](../supabase/scripts/stripe-catalog-price-ids.sql.template), replace placeholders, run in SQL editor.
- **Test-only local:** use sandbox IDs from [stripe-sandbox-catalog.md](./stripe-sandbox-catalog.md) (API maps them automatically when `sk_test_`).

Verify:

```sql
select slug, stripe_price_id from public.credit_packs where active = true order by sort_order;
select slug, price_monthly_cents, stripe_price_id from public.subscription_plans where slug in ('zadarmo','start','plus','pro');
```

### 3. Backend and PWA env

- `backend-ts/.env`: `STRIPE_SECRET_KEY`, `STRIPE_PUBLISHABLE_KEY`, `STRIPE_WEBHOOK_SECRET` (see [`.env.example`](../backend-ts/.env.example) for webhook event list).
- Optional subscription fallbacks when `subscription_plans.stripe_price_id` is null: `STRIPE_PRICE_ID_SUBSCRIPTION_START`, `_PLUS`, `_PRO` (legacy `basic`/`standard`/`premium` env names still map to the same slugs).
- `STRIPE_PRICE_ID_CREDITS` + `STRIPE_CREDITS_PER_PACK`: single-pack fallback only when **no** active `credit_packs` row has a valid `stripe_price_id`.
- PWA: `NUXT_PUBLIC_STRIPE_PUBLISHABLE_KEY` must be the same Stripe account as the backend.

### 4. Cache

After DB updates, flush Redis keys if `REDIS_URL` is set: `catalog:*` (or call `CatalogCacheService.invalidateCatalog()` from ops), or restart the API. Current keys: `catalog:plans-list:v7`, `catalog:billing-config:v9`, `catalog:subscription-plans:v2`, `catalog:credit-packs:v2`.

### 5. Smoke test

1. `GET /api/payments/credit-packs` — each pack has `price_id` starting with `price_`.
2. On `/platba`, user selects **Fyzická osoba / Firma**, fills billing + sees Payment Element (card, Google Pay, Apple Pay when available) on one screen; single **Zaplatiť** → `POST /api/payments/create-payment-intent-credits` or `create-payment-intent-subscription` with `{ price_id | plan_id, billing }` — billing is applied to the Stripe Customer **before** the invoice is finalized (IČO/DIČ on invoice PDF via `custom_fields` for companies), then Payment Element confirms in the same action.
3. `confirm-credits` / `confirm-subscription` run only on `/platba/vysledok` after Stripe success (inline navigation with `payment_intent` / `setup_intent` query params, or Stripe redirect return); `/platba` never calls confirm inline. Legacy `status=success` without an intent id still shows success. `setup_intent` returns supported for trial subscriptions.
4. Free plan: `POST /api/payments/activate-free-plan` with `{ plan_id, confirm_downgrade? }`.
5. Company invoice PDF: Stripe Dashboard invoice email toggles — [stripe-invoice-emails.md](./stripe-invoice-emails.md).

**Production operator checklist (before expecting wallets + invoice emails):**

| Step | Where | Action |
|------|-------|--------|
| Invoice PDF email | Dashboard → Settings → Emails → **Email customers about** | Enable **Successful payments** (test + live) |
| Optional subscription invoice | Dashboard → Billing → Subscriptions and emails | **Send finalized invoices and credit notes** |
| Google / Apple Pay | Dashboard → Settings → Payment method domains | Register + verify `jobbie.sk` and `www.jobbie.sk` (or run `register-stripe-payment-method-domains.mjs`) |
| Wallet methods | Dashboard → Settings → Payment methods | Apple Pay + Google Pay enabled |

After adding payment routes, **rebuild and restart** the Nest API (`npm run build` then restart `start:dev` / production process). A stale process returns `Cannot POST /api/payments/...` (404).

### Test vs live mode

- **Live** catalog: linked in hosted Supabase; use `sk_live_` / `pk_live_`.
- **Sandbox** catalog: separate Stripe test Prices — see [stripe-sandbox-catalog.md](./stripe-sandbox-catalog.md). Recreate with `node backend-ts/scripts/create-stripe-test-catalog.mjs`.
- Never mix test secret keys with live `price_...` IDs (or the reverse).

## PWA integration

- Pricing UI: `/cennik` — credit packs and subscription plans only (no per-action cost table). Packs from `GET /api/payments/credit-packs`; plans from `GET /api/plans`.
- Checkout UI: `/platba` — auth card uses `rounded-[24px]` + `overflow-hidden` (same as login). **Deferred** Payment Element mounts on load (catalog amount); PaymentIntent is created on **Zaplatiť** after billing validation so company data still reaches Stripe before payment. Shared appearance + Apple/Google Pay via `utils/stripe-payment-element-ui.ts` on checkout and saved payment method forms. **Result page:** `/platba/vysledok` — all post-payment fulfillment (`confirm-credits` / `confirm-subscription`, invoice ensure, retries) runs here only; after Stripe success on `/platba`, the PWA navigates with `payment_intent` or `setup_intent` (billing may be stashed in `sessionStorage` for confirm). `AuthMarketingSplitShell` success/failure/processing states; Stripe `return_url` from `ROUTES.checkoutResultUrl()`; failure CTA **Overiť platbu znova** retries fulfillment (not a new checkout).
- **Apple Pay / Google Pay:** Payment Element `wallets: auto`; server uses `payment_method_types: ['card']` (aligned with Elements — no `automatic_payment_methods` on PIs). Register **both** production hostnames (`jobbie.sk` and `www.jobbie.sk`) under Stripe Dashboard → **Settings → Payment method domains** (HTTPS required). Ops script: `node backend-ts/scripts/register-stripe-payment-method-domains.mjs` (then complete Dashboard verification). Samsung devices use Google Pay via Stripe — there is no separate Samsung Pay option. Wallets may not appear on `http://localhost`.
- Credits: `POST /api/payments/create-payment-intent-credits` with `billing` creates a standalone **PaymentIntent**; after success, backend issues a paid SK **Invoice** (`paid_out_of_band`). Fulfillment via `payment_intent.succeeded` / `confirm-credits`. Abandoned open credit invoices are voided; in-app faktúry list shows **paid** only.
- Subscriptions: `POST /api/payments/create-payment-intent-subscription` with `billing` → `confirm-subscription`; recurring invoices via Stripe Billing (`invoice.paid`, `invoice.payment_failed`, `invoice.payment_action_required`).
- Free plan: `POST /api/payments/activate-free-plan` (no Stripe session).
- Stripe Dashboard: [stripe-invoice-emails.md](./stripe-invoice-emails.md) (Invoicing + customer emails, test + live); company VAT via Tax ID Element / profile.

- Per-action costs (`CREDIT_COSTS`) appear in publish/promote wizards only, not on `/cennik`.

- `GET /api/billing/config` returns `creditPackages` + `subscriptionPlans` (Redis key `catalog:billing-config:v9`). After catalog changes, flush `catalog:*` Redis keys and hard-refresh the PWA.

- Checkout: [`usePricingCheckout`](../app-pwa/composables/usePricingCheckout.ts) + Stripe.js (`NUXT_PUBLIC_STRIPE_PUBLISHABLE_KEY`).

- Purchasable packs only: rows without `stripe_price_id` are hidden; see [`utils/credit-packs.ts`](../app-pwa/utils/credit-packs.ts).

- Error copy: sync [`utils/billing-errors.ts`](../app-pwa/utils/billing-errors.ts) with backend `billing-errors.ts`.

## Known TODOs

- When changing `CREDIT_PACKAGES` / `SUBSCRIPTION_PLAN_SPECS`, update seed alignment ([`billing-catalog.seed-alignment.ts`](../backend-ts/src/billing/billing-catalog.seed-alignment.ts)) and migrations if needed.



## How to modify safely



1. New spend action → add to `CREDIT_COSTS`, unique `refType`/`refId`, spec in `billing.config.spec.ts`.

2. New pack/plan → migration seed + Stripe Price + catalog service mapping.

3. Audit credit spend/reversal via `AuditService`.

4. Update this doc and [changelog.md](./changelog.md).

