import { BadRequestException } from '@nestjs/common';
import { AuthSecurityController } from './auth-security.controller';
import { AuthSecurityService } from './auth-security.service';
import { SessionCookieService } from './session/session-cookie.service';
import { AuditService } from '../audit/audit.service';

describe('AuthSecurityController.loginAttempt', () => {
  it('rejects client-reported login success', async () => {
    const controller = new AuthSecurityController(
      {
        requiresCaptchaForLogin: jest.fn(),
        verifyTurnstileToken: jest.fn(),
        getLoginStatus: jest.fn(),
        recordLoginAttempt: jest.fn(),
      } as unknown as AuthSecurityService,
      { recordAuthSecurityEvent: jest.fn() } as unknown as AuditService,
      { readCookies: jest.fn() } as unknown as SessionCookieService,
    );
    await expect(
      controller.loginAttempt(
        { email: 'user@test.com', success: true },
        { headers: {}, socket: { remoteAddress: '127.0.0.1' } } as never,
      ),
    ).rejects.toThrow(BadRequestException);
  });
});

describe('AuthSecurityService.getLoginStatus', () => {
  const lockedRow = (lastFailedIp: string) => ({
    locked_until: new Date(Date.now() + 10 * 60_000).toISOString(),
    last_failed_ip: lastFailedIp,
  });
  function serviceWithRow(row: Record<string, unknown> | null) {
    const chain = {
      select: () => chain,
      eq: () => chain,
      maybeSingle: async () => ({ data: row, error: null }),
    };
    const supabase = { getClient: () => ({ from: () => chain }) };
    return new AuthSecurityService(
      { get: () => undefined } as never,
      supabase as never,
      {} as never,
    );
  }

  it('blocks the IP that produced the failures', async () => {
    const svc = serviceWithRow(lockedRow('203.0.113.7'));
    const status = await svc.getLoginStatus('victim@test.com', '203.0.113.7');
    expect(status.allowed).toBe(false);
  });

  it('does not lock out a different IP (fake failures cannot DoS a victim)', async () => {
    const svc = serviceWithRow(lockedRow('203.0.113.7'));
    const status = await svc.getLoginStatus('victim@test.com', '198.51.100.2');
    expect(status).toEqual({ allowed: true, retry_after_seconds: null });
  });
});
