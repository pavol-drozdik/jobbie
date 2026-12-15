import express from 'express';
import { createServer, request, type Server } from 'http';
import type { AddressInfo } from 'net';
import { buildNestCorsOptions, createExpressCorsMiddleware } from './http-cors.util';

function call(server: Server, origin?: string): Promise<{ status: number; body: string; allow?: string }> {
  const { port } = server.address() as AddressInfo;
  return new Promise((resolve, reject) => {
    request({ host: '127.0.0.1', port, path: '/api/plans', headers: origin ? { Origin: origin } : {} }, (res) => {
      let body = '';
      res.on('data', (c) => (body += c));
      res.on('end', () =>
        resolve({ status: res.statusCode ?? 0, body, allow: res.headers['access-control-allow-origin'] as string }),
      );
    })
      .on('error', reject)
      .end();
  });
}

describe('CORS rejection in production', () => {
  const env = { ...process.env };
  let server: Server;
  const errors: unknown[] = [];

  beforeAll((done) => {
    process.env.NODE_ENV = 'production';
    process.env.CORS_ORIGINS = 'https://www.jobbie.sk';
    const app = express();
    app.use(createExpressCorsMiddleware(buildNestCorsOptions()));
    app.get('/api/plans', (_req, res) => void res.json({ ok: true }));
    app.use((err: unknown, _req: express.Request, res: express.Response, _next: express.NextFunction) => {
      errors.push(err);
      res.status(500).end();
    });
    server = createServer(app).listen(0, '127.0.0.1', done);
  });

  afterAll((done) => {
    process.env = env;
    server.close(done);
  });

  it('answers a request without Origin with 403, not an error', async () => {
    expect(await call(server)).toMatchObject({ status: 403 });
    expect(errors).toHaveLength(0);
  });

  it('answers an unknown origin with 403 and no allow header', async () => {
    const res = await call(server, 'https://evil.example');
    expect(res.status).toBe(403);
    expect(res.allow).toBeUndefined();
    expect(errors).toHaveLength(0);
  });

  it('still serves the website', async () => {
    expect(await call(server, 'https://www.jobbie.sk')).toMatchObject({
      status: 200,
      allow: 'https://www.jobbie.sk',
    });
  });
});
