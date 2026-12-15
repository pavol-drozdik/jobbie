/**
 * Single source of truth for links to the JOBBIE Facebook group.
 * Mirrors `backend-ts/src/common/facebook-group-url.util.ts` (keep both in sync).
 * Every placement gets its own `utm_content` so analytics can tell them apart.
 */
export const FACEBOOK_GROUP_BASE_URL = 'https://www.facebook.com/groups/brigadyjobbie'

export const FACEBOOK_GROUP_UTM_SOURCE = 'jobbie'

export type FacebookGroupWebContent =
  | 'paticka'
  | 'po-inzerate'
  | 'detail-ponuky'
  | 'po-registracii'

export type FacebookGroupEmailContent = 'potvrdenie-inzeratu' | 'upozornenie-ponuky'

export type FacebookGroupLinkParams =
  | { medium: 'web'; content: FacebookGroupWebContent }
  | { medium: 'email'; content: FacebookGroupEmailContent }

export function facebookGroupUrl(params: FacebookGroupLinkParams): string {
  const query = [
    ['utm_source', FACEBOOK_GROUP_UTM_SOURCE],
    ['utm_medium', params.medium],
    ['utm_content', params.content],
  ]
    .map(([k, v]) => `${k}=${encodeURIComponent(v)}`)
    .join('&')
  return `${FACEBOOK_GROUP_BASE_URL}?${query}`
}
