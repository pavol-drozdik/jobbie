import type { ProfileEmbed } from './payments'

export type SubscriptionStatus = 'active' | 'canceled' | 'past_due' | 'unpaid'

/** Row from `GET /admin/subscriptions`. */
export type SubscriptionRow = {
  id: string
  user_id: string
  plan_id: string
  status: SubscriptionStatus
  cancel_at_period_end: boolean
  current_period_end: string | null
  stripe_subscription_id: string | null
  stripe_customer_id: string | null
  created_at: string
  updated_at: string
  plan: { slug: string; name_sk: string; price_monthly_cents: number } | null
  user: ProfileEmbed
}

export type SubscriptionPlan = {
  id: string
  slug: string
  name_sk: string
  price_monthly_cents: number
  monthly_credits: number
  max_active_jobs: number
  max_cv_unlocks_monthly: number | null
  max_cv_contacts_monthly: number | null
  max_cv_pdf_downloads_monthly: number | null
  stripe_price_id: string | null
  sort_order: number
  active: boolean
  updated_at: string
}

export type CreditPack = {
  id: string
  slug: string | null
  name: string | null
  name_sk: string | null
  credits: number | null
  unit_amount: number | null
  currency: string | null
  stripe_price_id: string | null
  badge: string | null
  sort_order: number | null
  active: boolean | null
  updated_at: string | null
}

export type PlanCounts = {
  active: number
  canceled: number
  past_due: number
  unpaid: number
  canceling: number
}

/** `GET /admin/billing/catalog` */
export type BillingCatalog = {
  credit_packs: CreditPack[]
  plans: SubscriptionPlan[]
  plan_subscription_counts: Record<string, PlanCounts>
  stripe_dashboard_base: string
}
