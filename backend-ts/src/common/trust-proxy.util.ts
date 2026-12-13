import type { Express } from 'express';

/**
 * Makes `req.ip` the visitor's address instead of the reverse proxy's.
 *
 * Rate limits are counted per `req.ip`. Without this every visitor arrives from Caddy's container
 * address, so the whole site shares one bucket (e.g. 15 logins per minute for everybody).
 * Only private addresses are trusted: a client that reaches the API directly cannot spoof its IP.
 */
export function trustReverseProxy(app: Pick<Express, 'set'>): void {
  app.set('trust proxy', ['loopback', 'linklocal', 'uniquelocal']);
}
