import express from 'express';
import { createServer, get, type Server } from 'http';
import type { AddressInfo } from 'net';
import { lastValueFrom, of } from 'rxjs';
import { defaultNoStore } from './default-cache-control.middleware';
import {
  AnonymousCatalogCacheInterceptor,
  ANONYMOUS_CATALOG_CACHE_CONTROL,
} from './interceptors/anonymous-catalog-cache.interceptor';

function headers(server: Server, path: string): Promise<Record<string, unknown>> {
  const { port } = server.address() as AddressInfo;
  return new Promise((resolve, reject) => {
    get({ host: '127.0.0.1', port, path }, (res) => {
      res.resume();
      res.on('end', () => resolve(res.headers));
    }).on('error', reject);
  });
}

describe('API cache headers', () => {
  let server: Server;

  beforeAll((done) => {
    const app = express();
    app.use(defaultNoStore);
    app.get('/api/jobs/latest', (_req, res) => void res.json([]));
    app.get('/api/plans', (_req, res) => {
      res.setHeader('Cache-Control', 'public, max-age=300');
      res.json([]);
    });
    server = createServer(app).listen(0, '127.0.0.1', done);
  });

  afterAll((done) => void server.close(done));

  it('makes a response without its own header not cacheable', async () => {
    expect((await headers(server, '/api/jobs/latest'))['cache-control']).toBe('no-store');
  });

  it('keeps a header a route sets itself', async () => {
    expect((await headers(server, '/api/plans'))['cache-control']).toBe('public, max-age=300');
  });
});

describe('AnonymousCatalogCacheInterceptor', () => {
  function run(user?: unknown): Record<string, string> {
    const set: Record<string, string> = {};
    const ctx = {
      switchToHttp: () => ({
        getRequest: () => ({ method: 'GET', user }),
        getResponse: () => ({ setHeader: (k: string, v: string) => (set[k] = v) }),
      }),
    };
    void lastValueFrom(new AnonymousCatalogCacheInterceptor().intercept(ctx as never, { handle: () => of(null) }));
    return set;
  }

  it('lets browsers keep no stale list: they must revalidate every time', () => {
    const set = run();
    expect(set['Cache-Control']).toBe(ANONYMOUS_CATALOG_CACHE_CONTROL);
    expect(set['Cache-Control']).not.toMatch(/max-age=[1-9]/);
    expect(set['CDN-Cache-Control']).toMatch(/max-age=([0-9]|[1-5][0-9])$/);
  });

  it('never caches a signed-in list', () => {
    expect(run({ id: 'u1' })['Cache-Control']).toBe('private, no-store');
  });
});
