import { ConfigService } from '@nestjs/config';
import { JwtVerifyService } from './jwt-verify.service';
import { SupabaseService } from '../supabase/supabase.service';
import { ProfileAuthCacheService } from './profile-auth-cache.service';

type Factor = { factor_type?: string; status?: string };

function build(listFactors: jest.Mock) {
  const supabase = {
    getClient: () => ({ auth: { admin: { mfa: { listFactors } } } }),
  } as unknown as SupabaseService;
  return new JwtVerifyService(
    {} as ConfigService,
    supabase,
    {} as ProfileAuthCacheService,
  );
}

const ok = (factors: Factor[]) =>
  jest.fn().mockResolvedValue({ data: { factors }, error: null });

describe('JwtVerifyService.requiresMfaUpgrade', () => {
  it('accepts aal2 without looking up factors', async () => {
    const list = ok([{ factor_type: 'totp', status: 'verified' }]);
    expect(await build(list).requiresMfaUpgrade('u1', 'aal2')).toBe(false);
    expect(list).not.toHaveBeenCalled();
  });

  it('rejects aal1 when the user has a verified TOTP factor (Google sign-in before the code)', async () => {
    const list = ok([{ factor_type: 'totp', status: 'verified' }]);
    expect(await build(list).requiresMfaUpgrade('u1', 'aal1')).toBe(true);
  });

  it('accepts aal1 when the user has no MFA at all', async () => {
    expect(await build(ok([])).requiresMfaUpgrade('u1', 'aal1')).toBe(false);
  });

  it('ignores unverified (half-enrolled) TOTP factors', async () => {
    const list = ok([{ factor_type: 'totp', status: 'unverified' }]);
    expect(await build(list).requiresMfaUpgrade('u1', 'aal1')).toBe(false);
  });

  it('treats a missing aal claim like aal1', async () => {
    const list = ok([{ factor_type: 'totp', status: 'verified' }]);
    expect(await build(list).requiresMfaUpgrade('u1', null)).toBe(true);
  });

  it('fails closed when the factor lookup errors or throws', async () => {
    const errored = jest
      .fn()
      .mockResolvedValue({ data: null, error: { message: 'boom' } });
    expect(await build(errored).requiresMfaUpgrade('u1', 'aal1')).toBe(true);
    const thrown = jest.fn().mockRejectedValue(new Error('network'));
    expect(await build(thrown).requiresMfaUpgrade('u1', 'aal1')).toBe(true);
  });

  it('caches the lookup per user so aal1 traffic does not hammer the admin API', async () => {
    const list = ok([]);
    const svc = build(list);
    await svc.requiresMfaUpgrade('u1', 'aal1');
    await svc.requiresMfaUpgrade('u1', 'aal1');
    await svc.requiresMfaUpgrade('u2', 'aal1');
    expect(list).toHaveBeenCalledTimes(2);
  });

  it('does not cache failures (a transient error must not lock the user out for a minute)', async () => {
    const list = jest
      .fn()
      .mockResolvedValueOnce({ data: null, error: { message: 'boom' } })
      .mockResolvedValueOnce({ data: { factors: [] }, error: null });
    const svc = build(list);
    expect(await svc.requiresMfaUpgrade('u1', 'aal1')).toBe(true);
    expect(await svc.requiresMfaUpgrade('u1', 'aal1')).toBe(false);
  });
});
