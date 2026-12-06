/** Short "Browser · OS" label from a user-agent string (best effort, no dependency). */
export function userAgentLabel(ua: string | null | undefined): string {
  if (!ua) return '—'
  const browser =
    /Edg\//.test(ua) ? 'Edge'
      : /OPR\//.test(ua) ? 'Opera'
        : /Firefox\//.test(ua) ? 'Firefox'
          : /Chrome\//.test(ua) ? 'Chrome'
            : /Safari\//.test(ua) ? 'Safari'
              : null
  const os =
    /iPhone|iPad|iPod/.test(ua) ? 'iOS'
      : /Android/.test(ua) ? 'Android'
        : /Windows/.test(ua) ? 'Windows'
          : /Mac OS X|Macintosh/.test(ua) ? 'macOS'
            : /Linux/.test(ua) ? 'Linux'
              : null
  if (!browser && !os) return ua.length > 60 ? `${ua.slice(0, 60)}…` : ua
  return [browser, os].filter(Boolean).join(' · ')
}
