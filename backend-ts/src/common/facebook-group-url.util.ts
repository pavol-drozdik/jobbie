/**
 * Single source of truth for links to the JOBBIE Facebook group in e-mails.
 * Mirrors `app-pwa/utils/facebook-group-url.ts` (keep both in sync).
 */
export const FACEBOOK_GROUP_BASE_URL =
  'https://www.facebook.com/groups/brigadyjobbie';

export const FACEBOOK_GROUP_UTM_SOURCE = 'jobbie';

/** Allowed `utm_content` values per medium — one per placement. */
export type FacebookGroupLinkParams =
  | {
      medium: 'web';
      content: 'paticka' | 'po-inzerate' | 'detail-ponuky' | 'po-registracii';
    }
  | {
      medium: 'email';
      content: 'potvrdenie-inzeratu' | 'upozornenie-ponuky';
    };

/** Raw (unescaped) URL; run through `escapeHtml` before putting it in an href. */
export function facebookGroupUrl(params: FacebookGroupLinkParams): string {
  const query = [
    ['utm_source', FACEBOOK_GROUP_UTM_SOURCE],
    ['utm_medium', params.medium],
    ['utm_content', params.content],
  ]
    .map(([k, v]) => `${k}=${encodeURIComponent(v)}`)
    .join('&');
  return `${FACEBOOK_GROUP_BASE_URL}?${query}`;
}
