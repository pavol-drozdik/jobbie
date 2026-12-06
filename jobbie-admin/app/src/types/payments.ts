/** `GET /admin/payments/summary` */
export type PaymentsSummary = {
  webhooks_7d: { received: number; processing: number; processed: number; failed: number }
  webhooks_failed_total: number
  webhooks_stuck: number
  webhook_stuck_minutes: number
  /** Counts are exact; amount sums may cover only the first 1000 rows (`sum_partial`). */
  financial_30d: {
    refund: { count: number; amount_cents: number }
    dispute: { count: number; amount_cents: number }
    sum_partial: boolean
  }
  fulfillments_30d: { count: number; credits: number; sum_partial: boolean }
  invoice_emails: { stuck: number; sent_30d: number; stale_minutes: number }
  stripe_dashboard_base: string
}

export type WebhookEventRow = {
  stripe_event_id: string
  event_type: string
  received_at: string
  processing_status: 'received' | 'processing' | 'processed' | 'failed'
  error_message: string | null
  http_status: number | null
}

export type FinancialEventRow = {
  id: string
  created_at: string
  stripe_event_id: string | null
  category: string
  amount_cents: number | null
  currency: string | null
  charge_id: string | null
  metadata: Record<string, unknown> | null
}

export type ProfileEmbed = { display_name: string | null; company_name: string | null } | null

export type FulfillmentRow = {
  payment_intent_id: string
  user_id: string
  credits: number
  created_at: string
  user: ProfileEmbed
}

export type InvoiceEmailRow = {
  stripe_invoice_id: string
  recipient_email: string
  status: 'sending' | 'sent'
  claimed_at: string
  sent_at: string
}
