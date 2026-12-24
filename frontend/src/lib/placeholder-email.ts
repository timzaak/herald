/**
 * Third-party sign-ins with no address (Apple hidden email, WeChat, Facebook)
 * get a deterministic placeholder email. Keep the suffix list in lockstep with
 * `is_placeholder_email` in backend/domain/src/oauth/value_objects.rs.
 */
const PLACEHOLDER_EMAIL_SUFFIXES = [
  '@apple.placeholder',
  '@wechat.placeholder',
  '@facebook.placeholder',
] as const

export function isPlaceholderEmail(email?: string | null): boolean {
  if (!email) return false
  const normalized = email.trim().toLowerCase()
  return PLACEHOLDER_EMAIL_SUFFIXES.some((suffix) => normalized.endsWith(suffix))
}
