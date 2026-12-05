import { describe, expect, it, vi } from 'vitest'
import type { SupabaseClient } from '@supabase/supabase-js'
import { resolvePasswordUpdateMfa } from '~/utils/password-update-mfa'
import { mapSupabaseResetError } from '~/utils/map-supabase-reset-error'
import { S } from '~/utils/strings'

function supabaseMock(opts: {
  currentLevel: 'aal1' | 'aal2' | null
  nextLevel: 'aal1' | 'aal2' | null
  factors?: Array<{ id: string; factor_type: string; status: string }>
  aalError?: { message: string }
}) {
  return {
    auth: {
      mfa: {
        getAuthenticatorAssuranceLevel: vi.fn(async () =>
          opts.aalError
            ? { data: null, error: opts.aalError }
            : { data: { currentLevel: opts.currentLevel, nextLevel: opts.nextLevel }, error: null },
        ),
        listFactors: vi.fn(async () => ({
          data: { all: opts.factors ?? [], totp: (opts.factors ?? []).filter((f) => f.factor_type === 'totp') },
          error: null,
        })),
      },
    },
  } as unknown as SupabaseClient
}

describe('resolvePasswordUpdateMfa', () => {
  it('needs no step-up when the account has no MFA', async () => {
    const sb = supabaseMock({ currentLevel: 'aal1', nextLevel: 'aal1' })
    expect(await resolvePasswordUpdateMfa(sb)).toEqual({ required: false })
  })

  it('needs no step-up when the session is already AAL2', async () => {
    const sb = supabaseMock({ currentLevel: 'aal2', nextLevel: 'aal2' })
    expect(await resolvePasswordUpdateMfa(sb)).toEqual({ required: false })
  })

  it('requires the verified TOTP factor when MFA is enabled and the session is AAL1 (recovery link / re-auth)', async () => {
    const sb = supabaseMock({
      currentLevel: 'aal1',
      nextLevel: 'aal2',
      factors: [
        { id: 'pending', factor_type: 'totp', status: 'unverified' },
        { id: 'totp-1', factor_type: 'totp', status: 'verified' },
      ],
    })
    expect(await resolvePasswordUpdateMfa(sb)).toEqual({ required: true, factorId: 'totp-1' })
  })

  it('reports a missing factor when AAL2 is required but no verified TOTP exists', async () => {
    const sb = supabaseMock({ currentLevel: 'aal1', nextLevel: 'aal2', factors: [] })
    expect(await resolvePasswordUpdateMfa(sb)).toEqual({ required: true, factorId: null })
  })

  it('does not block the update when the assurance level cannot be read', async () => {
    const sb = supabaseMock({ currentLevel: null, nextLevel: null, aalError: { message: 'network' } })
    expect(await resolvePasswordUpdateMfa(sb)).toEqual({ required: false })
  })
})

describe('mapSupabaseResetError (MFA)', () => {
  it('explains that the 2FA code is required instead of a generic failure', () => {
    const msg = 'AAL2 session is required to update email or password when MFA is enabled.'
    expect(mapSupabaseResetError('insufficient_aal', msg)).toBe(S.passwordUpdateMfaRequired)
    expect(mapSupabaseResetError('insufficient_aal', msg, 'settings')).toBe(S.passwordUpdateMfaRequired)
    expect(mapSupabaseResetError(undefined, msg)).toBe(S.passwordUpdateMfaRequired)
    expect(S.passwordUpdateMfaRequired).not.toBe(S.resetPasswordSaveFailed)
  })
})
