/** `850` → `850 ms`, `12_400` → `12,4 s`, `125_000` → `2 min 5 s`. */
export function formatDurationMs(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return '—'
  if (ms < 1000) return `${Math.round(ms)} ms`
  if (ms < 60_000) return `${(ms / 1000).toLocaleString('sk-SK', { maximumFractionDigits: 1 })} s`
  const min = Math.floor(ms / 60_000)
  const sec = Math.round((ms % 60_000) / 1000)
  return sec ? `${min} min ${sec} s` : `${min} min`
}

/** Minutes → `15 min`, `2 h`, `1 deň`, `7 dní`. */
export function formatIntervalMinutes(min: number | null | undefined): string {
  if (min == null) return '—'
  if (min < 60) return `${min} min`
  if (min < 1440) return `${Math.round(min / 60)} h`
  const days = Math.round(min / 1440)
  return days === 1 ? '1 deň' : days < 5 ? `${days} dni` : `${days} dní`
}
