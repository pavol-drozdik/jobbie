/**
 * Local admin API base URL.
 * Desktop (Tauri): the native shell injects `window.jobbieAdmin.apiBaseUrl` with the port it
 * actually bound (3099, or the next free port up to 3109). Browser dev falls back to Vite env.
 */
function resolveAdminApiBaseUrl(): string {
  const injected =
    typeof window !== 'undefined' ? window.jobbieAdmin?.apiBaseUrl?.trim() : ''
  const raw = injected || import.meta.env.VITE_ADMIN_API_URL?.trim() || 'http://127.0.0.1:3099'
  return raw.replace(/\/$/, '')
}

export const ADMIN_API_BASE_URL = resolveAdminApiBaseUrl()
