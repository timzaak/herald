/**
 * Completion marker: localStorage `herald.onboarding.{realmId}.{userId}` — per realm+user, never deleted.
 * Signup signal: sessionStorage consume-once flag holding the NEW realm's id; only that realm's
 * orchestrator may consume it (a stray signal must not flavor an unrelated realm).
 */

const COMPLETION_KEY_PREFIX = 'herald.onboarding.'
const SIGNUP_SIGNAL_KEY = 'herald.onboarding.signup-signal'

export function onboardingCompletionKey(realmId: string, userId: string): string {
  return `${COMPLETION_KEY_PREFIX}${realmId}.${userId}`
}

export type OnboardingCompletionStatus = 'complete' | 'incomplete' | 'unavailable'

export function readOnboardingCompletion(
  realmId: string,
  userId: string
): OnboardingCompletionStatus {
  try {
    return window.localStorage.getItem(onboardingCompletionKey(realmId, userId)) === 'completed'
      ? 'complete'
      : 'incomplete'
  } catch {
    // Storage unavailable (privacy mode, quota): caller renders no guidance.
    return 'unavailable'
  }
}

export function writeOnboardingCompletion(realmId: string, userId: string): void {
  try {
    window.localStorage.setItem(onboardingCompletionKey(realmId, userId), 'completed')
  } catch {
    // Failed write just means the guidance re-appears next session.
  }
}

export function markSignupSignal(realmId: string): void {
  try {
    window.sessionStorage.setItem(SIGNUP_SIGNAL_KEY, realmId)
  } catch {
    // Best-effort: fallback is the generic welcome variant.
  }
}

export function consumeSignupSignal(realmId: string): boolean {
  try {
    if (window.sessionStorage.getItem(SIGNUP_SIGNAL_KEY) !== realmId) return false
    window.sessionStorage.removeItem(SIGNUP_SIGNAL_KEY)
    return true
  } catch {
    return false
  }
}
