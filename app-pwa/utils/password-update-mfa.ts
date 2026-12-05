import type { SupabaseClient } from '@supabase/supabase-js'
import { collectMfaFactors, findTotpFactor, type MfaListFactorsData } from '~/utils/mfa-aal2'

/**
 * Supabase Auth rejects `updateUser({ password | email })` with `insufficient_aal` when the user
 * has MFA enabled and the session is only AAL1 — which is always the case right after a recovery
 * link (`verifyOtp`) or a password re-auth (`signInWithPassword`). Callers must then collect a
 * TOTP code and elevate with `elevateToAal2WithTotpCode` before updating.
 */
export type PasswordUpdateMfa =
  | { required: false }
  | { required: true; factorId: string }
  /** AAL2 is required but there is no verified TOTP factor to step up with. */
  | { required: true; factorId: null }

export async function resolvePasswordUpdateMfa(
  supabase: SupabaseClient,
): Promise<PasswordUpdateMfa> {
  const { data: aal, error } = await supabase.auth.mfa.getAuthenticatorAssuranceLevel()
  if (error || !aal) {
    // Let updateUser decide; an insufficient_aal error is still mapped to a clear message.
    return { required: false }
  }
  if (aal.currentLevel === 'aal2' || aal.nextLevel !== 'aal2') {
    return { required: false }
  }
  const { data } = await supabase.auth.mfa.listFactors()
  const factor = findTotpFactor(collectMfaFactors(data as MfaListFactorsData | null), 'verified')
  return { required: true, factorId: factor?.id ?? null }
}

