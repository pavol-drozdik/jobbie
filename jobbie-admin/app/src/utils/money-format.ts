/** `1234` cents + `eur` → `12,34 €` (sk-SK). */
export function formatCents(cents: number | null | undefined, currency: string | null | undefined = 'eur'): string {
  if (cents == null) return '—'
  try {
    return new Intl.NumberFormat('sk-SK', {
      style: 'currency',
      currency: (currency || 'eur').toUpperCase(),
    }).format(cents / 100)
  } catch {
    return `${(cents / 100).toFixed(2)} ${(currency || '').toUpperCase()}`
  }
}

/** Company name, else display name, else a short id. */
export function profileLabel(
  p: { display_name?: string | null; company_name?: string | null } | null | undefined,
  id?: string,
): string {
  return p?.company_name?.trim() || p?.display_name?.trim() || (id ? `${id.slice(0, 8)}…` : '—')
}
