/** `GET /admin/security/summary` */
export type SecuritySummary = {
  failed_logins_24h: number
  failed_logins_7d: number
  successful_logins_24h: number
  locked_accounts: number
  active_api_sessions_24h: number
}

export type AuthSecurityEventRow = {
  id: string
  created_at: string
  email_normalized: string | null
  actor_user_id: string | null
  event_kind: string
  success: boolean | null
  ip: string | null
  user_agent: string | null
  device_id: string | null
  metadata: Record<string, unknown> | null
}

export type LoginLockoutRow = {
  email_normalized: string
  failed_count: number
  locked_until: string | null
  last_failed_ip: string | null
  updated_at: string
}

export type ApiSessionRow = {
  id: string
  device_id: string | null
  user_agent: string | null
  last_ip: string | null
  created_at: string
  last_seen_at: string
  last_step_up_at: string | null
  revoked_at: string | null
}

export type DeviceSessionRow = {
  id: string
  device_id: string
  user_agent: string | null
  last_ip: string | null
  last_seen: string
  created_at: string
}

/** `GET /admin/users/:id/sessions` */
export type UserSessions = { sessions: ApiSessionRow[]; devices: DeviceSessionRow[] }
