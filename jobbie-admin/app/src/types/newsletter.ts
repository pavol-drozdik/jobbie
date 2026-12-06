export type NewsletterSyncStatus = 'pending' | 'synced' | 'failed'

/** Row from `GET /admin/newsletter/subscribers`. */
export type NewsletterSubscriber = {
  id: string
  email: string
  name: string | null
  consent: boolean
  mailerlite_status: NewsletterSyncStatus
  created_at: string
}

/** `GET /admin/newsletter/summary` (sync counts are for consenting subscribers). */
export type NewsletterSummary = {
  consenting: number
  withdrawn: number
  synced: number
  pending: number
  failed: number
  new_30d: number
}
