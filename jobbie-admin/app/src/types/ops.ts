export type CronJobState = 'ok' | 'error' | 'running' | 'stuck' | 'overdue' | 'never'

export type CronJobRow = {
  job_name: string
  label: string
  schedule: string | null
  interval_minutes: number | null
  state: CronJobState
  last_started_at?: string | null
  last_finished_at?: string | null
  last_status?: 'ok' | 'error' | 'running' | null
  last_duration_ms?: number | null
  last_error?: string | null
  last_ok_at?: string | null
  runs_24h?: number | null
  errors_24h?: number | null
}

export type CronRunRow = {
  id: string
  job_name: string
  instance: string | null
  started_at: string
  finished_at: string | null
  status: 'ok' | 'error' | 'running'
  duration_ms: number | null
  error_message: string | null
}

export type ApiDailyRow = {
  day: string
  sampled_requests: number
  errors_5xx_sampled: number
  errors_4xx_sampled: number
  errors_5xx_logged: number
  p95_ms: number | null
}

export type ApiRouteRow = {
  method: string
  route: string
  sampled_requests: number
  errors_5xx_sampled: number
  errors_4xx_sampled: number
  errors_5xx_logged: number
  p50_ms: number | null
  p95_ms: number | null
  max_ms: number | null
}

export type ApiSummary = {
  days: number
  daily: ApiDailyRow[]
  routes: ApiRouteRow[]
  sample_rate: number | null
}

export type ApiErrorRow = {
  id: string
  occurred_at: string
  method: string
  path: string
  status_code: number
  latency_ms: number
  user_id: string | null
  request_id: string | null
}

export type UploadsSummary = {
  pending: number
  stuck: number
  failed_7d: number
  processing_failed_7d: number
  processing_stuck: number
  completed_7d: number
  max_age_minutes: number
}

export type UploadRow = {
  id: string
  user_id: string
  bucket_id: string
  object_path: string
  purpose: string
  original_filename: string
  declared_mime: string
  expected_size_bytes: number
  status: 'pending' | 'completed' | 'failed'
  processing_status: string | null
  created_at: string
  completed_at: string | null
  processed_at: string | null
  user: { display_name: string | null; company_name: string | null } | null
}

export type SearchHit = {
  kind: 'user' | 'job' | 'company_ad' | 'invoice' | 'webhook'
  id: string
  title: string | null
  subtitle: string | null
  to: string
}
