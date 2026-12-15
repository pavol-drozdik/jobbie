import type { RequestHandler } from 'express';
import type { CorsOptions } from '@nestjs/common/interfaces/external/cors-options.interface';
import { isNodeProduction, parseCorsOriginsFromEnv } from './runtime-env.util';

type CorsFactory = (options: CorsOptions) => RequestHandler;

// `cors` is CJS (`module.exports = fn`). `import cors from 'cors'` compiles to
// `cors_1.default(...)` and crashes without `esModuleInterop` in tsconfig.
// eslint-disable-next-line @typescript-eslint/no-require-imports
const corsFactory = require('cors') as CorsFactory;

const CORS_METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'OPTIONS'] as const;
const CORS_HEADERS = [
  'Content-Type',
  'Authorization',
  'Accept',
  'X-CSRF-Token',
  'sentry-trace',
  'baggage',
];

/**
 * Default dev origin allowlist used when `CORS_ORIGINS` is unset outside of
 * production. We avoid a reflective CORS origin (echoing any Origin header
 * any Origin header alongside `Access-Control-Allow-Credentials: true`) so a
 * preview/staging deployment misconfigured with `NODE_ENV=development`
 * cannot serve authenticated responses to an arbitrary attacker page.
 */
const DEFAULT_DEV_ORIGINS = [
  'http://localhost:3000',
  'http://localhost:3001',
  'http://127.0.0.1:3000',
  'http://127.0.0.1:3001',
];

/**
 * Liveness/monitoring paths — skip credentialed CORS when there is no `Origin`
 * header (Docker, curl, Netdata, JOBBIE Admin Infra). Browser probes from the
 * PWA still run CORS. `/metrics` remains protected by METRICS_BEARER_TOKEN.
 *
 * /api/payments/webhook — Stripe posts webhooks server-to-server with no Origin
 * header; the event is authenticated by Stripe signature verification, not CORS.
 *
 * /robots.txt, /favicon.ico — crawlers and browsers fetch these public, non-
 * credentialed well-known paths with no Origin. Rejecting them as CORS errors
 * only produces unhandled-error noise, so let the request route normally.
 */
const CORS_BYPASS_PATHS = new Set([
  '/health',
  '/metrics',
  '/api/payments/webhook',
  '/robots.txt',
  '/favicon.ico',
]);

/**
 * Public read-only routes fetched by Nitro SSR (CF Worker) without an Origin header.
 * Browsers always send Origin, so bypassing here doesn't weaken browser CORS protection.
 * Auth guards still protect any private sub-routes within these prefixes.
 *
 * /api/seo/      — sitemap, feeds (Nuxt server routes)
 * /api/blog      — blog list + /api/blog/:slug (blog detail SSR)
 * /api/jobs/     — /api/jobs/:id (job detail SSR via /ponuka/:id)
 * /api/company-ads — catalog + /api/company-ads/:id (ad detail SSR via /profesionali/:id)
 * /api/search    — job search used by /pracovne-ponuky and /zahranicne-pracovne-ponuky SSR
 */
const CORS_BYPASS_PREFIXES = [
  '/api/seo/',
  '/api/blog',
  '/api/jobs/',
  '/api/company-ads',
  '/api/search',
] as const;

export function shouldBypassCors(path: string, method = 'GET'): boolean {
  if (CORS_BYPASS_PATHS.has(path)) return true;
  // Prefixes cover authenticated, state-changing sub-routes too (e.g. POST
  // /api/company-ads/:id/...). SSR only reads, so only safe methods may skip CORS.
  const m = method.toUpperCase();
  if (m !== 'GET' && m !== 'HEAD') return false;
  return CORS_BYPASS_PREFIXES.some((prefix) => path.startsWith(prefix));
}

/**
 * True when the request has no browser Origin (or Undici's opaque `Origin: null`).
 * Used with {@link shouldBypassCors} for liveness/SEO probe paths only.
 */
export function isCorsProbeOrigin(origin: string | undefined): boolean {
  if (!origin) return true;
  return origin === 'null';
}

function resolveAllowedOrigins(): string[] {
  const fromEnv = parseCorsOriginsFromEnv(process.env.CORS_ORIGINS);
  if (fromEnv && fromEnv.length > 0) return fromEnv;
  if (isNodeProduction()) {
    // main.ts boot guard exits before we reach this branch — but be safe.
    return [];
  }
  return DEFAULT_DEV_ORIGINS;
}

/** Thrown by the origin check; answered with 403, not reported as a server error. */
export class CorsRejectedError extends Error {
  constructor() {
    super('Not allowed by CORS');
    this.name = 'CorsRejectedError';
  }
}

function makeOriginValidator(allowed: string[]) {
  return (
    origin: string | undefined,
    callback: (err: Error | null, allow?: boolean) => void,
  ): void => {
    // Non-browser requests have no Origin header. In production we reject on API
    // routes because credentialed PWA calls must carry Origin (see
    // shouldBypassCors for /health, /metrics, and /api/seo/*). Dev tolerates missing Origin for curl.
    if (!origin) {
      if (isNodeProduction()) {
        callback(new CorsRejectedError());
        return;
      }
      callback(null, true);
      return;
    }
    if (allowed.includes(origin)) {
      callback(null, true);
      return;
    }
    callback(new CorsRejectedError());
  };
}

/**
 * Express / Nest HTTP CORS. Always allowlist-based — never reflective. In
 * production `CORS_ORIGINS` is required (main.ts exits if missing). In
 * non-production we fall back to a fixed localhost allowlist.
 */
export function buildNestCorsOptions(): CorsOptions {
  const allowed = resolveAllowedOrigins();
  return {
    credentials: true,
    methods: [...CORS_METHODS],
    allowedHeaders: [...CORS_HEADERS],
    origin: makeOriginValidator(allowed),
  };
}

/**
 * Express CORS middleware — stable CJS load (see corsFactory above).
 *
 * A rejected origin gets a plain 403. Bots and scanners call the API without an Origin all
 * day; as an unhandled 500 every one of them became a Sentry error.
 */
export function createExpressCorsMiddleware(options: CorsOptions): RequestHandler {
  const cors = corsFactory(options);
  return (req, res, next) =>
    cors(req, res, (err?: unknown) => {
      if (err instanceof CorsRejectedError) {
        res.status(403).json({ statusCode: 403, message: 'Origin not allowed' });
        return;
      }
      next(err);
    });
}

type SocketIoCorsOrigin =
  | boolean
  | string[]
  | ((
      origin: string | undefined,
      callback: (err: Error | null, ok?: boolean) => void,
    ) => void);

/**
 * Socket.IO `cors.origin` option aligned with {@link buildNestCorsOptions}.
 */
export function buildSocketIoCorsOrigin(): SocketIoCorsOrigin {
  const allowed = resolveAllowedOrigins();
  return makeOriginValidator(allowed);
}
