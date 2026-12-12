export type AdminUserListItem = {
  id: string
  email: string | null
  display_name: string | null
  company_name: string | null
  role?: 'company' | 'individual' | null
  app_role: string | null
  account_status: string | null
  created_at: string
  last_sign_in_at?: string | null
}

export type AdminUsersPage = {
  items: AdminUserListItem[]
  total: number
  next_cursor: string | null
}

export type AdminUserDetail = AdminUserListItem & {
  credits: number
}
