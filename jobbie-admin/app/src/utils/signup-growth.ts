/** Running total of registered accounts per day, starting from the total before the period. */
export function cumulativeSignups(
  daily: Array<{ day: string; signups: number }>,
  before: number,
): Array<{ day: string; total: number }> {
  let total = before
  return daily.map((r) => {
    total += r.signups
    return { day: r.day, total }
  })
}

/** Growth of the registered base over the period in %, one decimal; null when there was no base. */
export function growthPct(before: number, netNew: number): number | null {
  if (before <= 0) return null
  return Math.round((netNew / before) * 1000) / 10
}
