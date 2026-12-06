type ProfileRef = { display_name: string | null; company_name: string | null } | null

export type CreditBalanceSummary = {
  outstanding_credits: number
  outstanding_users: number
  dated_credits: number
  dated_30d_credits: number
  past_dated_credits: number
  past_dated_users: number
  by_source: Partial<Record<'purchase' | 'subscription_grant' | 'free_grant' | 'adjustment', number>>
}

export type CreditHolder = {
  id: string
  display_name: string | null
  company_name: string | null
  app_role: string | null
  credits: number
}

export type CreditsSummaryResponse = {
  summary: CreditBalanceSummary
  top_holders: CreditHolder[]
}

export type DatedCreditUser = {
  user_id: string
  credits_dated: number
  credits_past_dated: number
  lots: number
  next_date: string
  display_name: string | null
  company_name: string | null
  balance: number | null
}

export type CreditLot = {
  id: string
  amount_initial: number
  amount_remaining: number
  source: 'purchase' | 'subscription_grant' | 'free_grant' | 'adjustment'
  expires_at: string | null
  grant_period: string | null
  stripe_invoice_id: string | null
  payment_intent_id: string | null
  created_at: string
}

export type PromotionsSummary = {
  jobs_active_by_kind: Record<string, number>
  company_ads_active: number
  ending_3d: number
  credits_spent_since: number
  purchases_since: number
}

export type PromotionRow = {
  id: string
  job_id?: string
  company_ad_id?: string
  owner_id: string
  kind: string
  starts_at: string
  ends_at: string
  credits_spent: number
  created_at: string
  job?: { title: string | null } | null
  ad?: { title: string | null } | null
  owner: ProfileRef
}

export type CvUsagePlan = {
  slug: string
  name_sk: string
  max_cv_unlocks_monthly: number | null
  max_cv_contacts_monthly: number | null
  max_cv_pdf_downloads_monthly: number | null
}

export type CvUsageRow = {
  company_id: string
  unlocks_count: number
  contacts_count: number
  pdf_downloads_count: number
  updated_at: string
  profile: ProfileRef
  plan: CvUsagePlan | null
  max_ratio: number | null
}

export type CvUsageResponse = {
  month: string
  totals: {
    companies: number
    unlocks: number
    contacts: number
    pdf_downloads: number
    near_limit: number
    at_limit: number
  }
  truncated: boolean
  items: CvUsageRow[]
}

export type JobAlertStats = {
  active: number
  inactive: number
  by_frequency: Record<string, number>
  never_matched_14d: number
  jobs_sent_since: number
  alerts_notified_since: number
  saved_searches_notify: number
}

export type JobAlertsSummary = {
  stats: JobAlertStats
  daily: { day: string; jobs_sent: number; alerts_notified: number }[]
  days: number
}

export type NeverMatchedAlert = {
  id: string
  user_id: string
  name: string
  keywords: string
  location: string
  categories: string[] | null
  frequency: string
  created_at: string
}
