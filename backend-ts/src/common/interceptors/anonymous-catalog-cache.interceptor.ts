import {
  CallHandler,
  ExecutionContext,
  Injectable,
  NestInterceptor,
} from '@nestjs/common';
import { Observable } from 'rxjs';

/**
 * Anonymous catalog GETs: browsers must revalidate every time (`no-cache`, answered cheaply with
 * 304 via ETag), so a new or deleted job shows up at once. Cloudflare may keep a copy for a few
 * seconds (`CDN-Cache-Control`). Never cache authenticated lists.
 *
 * A plain `max-age` is not enough: Cloudflare's "Browser Cache TTL" raises it to 4 hours.
 */
export const ANONYMOUS_CATALOG_CACHE_CONTROL = 'no-cache';
export const ANONYMOUS_CATALOG_CDN_CACHE_CONTROL = 'public, max-age=15';

@Injectable()
export class AnonymousCatalogCacheInterceptor implements NestInterceptor {
  intercept(context: ExecutionContext, next: CallHandler): Observable<unknown> {
    const http = context.switchToHttp();
    const req = http.getRequest<{ method?: string; user?: unknown }>();
    const res = http.getResponse<{ setHeader?: (name: string, value: string) => void }>();
    if (req.method === 'GET' && res.setHeader) {
      if (req.user) {
        res.setHeader('Cache-Control', 'private, no-store');
      } else {
        res.setHeader('Cache-Control', ANONYMOUS_CATALOG_CACHE_CONTROL);
        res.setHeader('CDN-Cache-Control', ANONYMOUS_CATALOG_CDN_CACHE_CONTROL);
      }
    }
    return next.handle();
  }
}
