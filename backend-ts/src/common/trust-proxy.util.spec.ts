import express from 'express';
import { createServer, get, type Server } from 'http';
import type { AddressInfo } from 'net';
import { trustReverseProxy } from './trust-proxy.util';

function requestIp(server: Server, forwardedFor: string): Promise<string> {
  const { port } = server.address() as AddressInfo;
  return new Promise((resolve, reject) => {
    get({ host: '127.0.0.1', port, headers: { 'X-Forwarded-For': forwardedFor } }, (res) => {
      let body = '';
      res.on('data', (chunk) => (body += chunk));
      res.on('end', () => resolve(body));
    }).on('error', reject);
  });
}

describe('trustReverseProxy', () => {
  let server: Server;

  beforeAll((done) => {
    const app = express();
    trustReverseProxy(app);
    app.get('/', (req, res) => void res.send(req.ip));
    server = createServer(app).listen(0, '127.0.0.1', done);
  });

  afterAll((done) => void server.close(done));

  it('gives two visitors behind the proxy different addresses', async () => {
    expect(await requestIp(server, '203.0.113.10')).toBe('203.0.113.10');
    expect(await requestIp(server, '198.51.100.20')).toBe('198.51.100.20');
  });

  it('ignores addresses a visitor puts in front of the real one', async () => {
    expect(await requestIp(server, '1.2.3.4, 203.0.113.10')).toBe('203.0.113.10');
  });
});
