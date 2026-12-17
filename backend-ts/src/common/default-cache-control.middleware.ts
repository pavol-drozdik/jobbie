import type { NextFunction, Request, Response } from 'express';

/**
 * API responses are not cacheable unless a route says otherwise (`@Header('Cache-Control', …)`
 * or an interceptor, which replace this value).
 *
 * Without an explicit header Cloudflare applies its "Browser Cache TTL" (4 hours) and may store
 * the response at the edge, so new and deleted jobs stayed invisible or visible for hours.
 */
export function defaultNoStore(_req: Request, res: Response, next: NextFunction): void {
  res.setHeader('Cache-Control', 'no-store');
  next();
}
