/**
 * Placeholder mailbox detection.
 *
 * Third-party sign-ins that return no address (Apple with a hidden email,
 * WeChat, Facebook without the email permission) get accounts with a
 * deterministic placeholder email such as `{sub}@apple.placeholder`. Keep
 * this suffix list in lockstep with the backend constants in
 * `backend/domain/src/oauth/value_objects.rs` — the backend's
 * `is_placeholder_email` uses the same closed set.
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
