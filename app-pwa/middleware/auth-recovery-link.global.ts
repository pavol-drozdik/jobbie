import { resolveStrayRecoveryRedirect } from '~/utils/auth-recovery'

/** Recovery email links that fell back to the Site URL root still reach the reset page. */
export default defineNuxtRouteMiddleware((to) => {
  const target = resolveStrayRecoveryRedirect(to.path, to.query)
  if (!target) return
  return navigateTo({ path: target, query: to.query }, { replace: true })
})
