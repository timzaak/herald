import { describe, it, expect } from 'vitest'
import { isPlaceholderEmail } from '@/lib/placeholder-email'

// WHY: the predicate drives the non-skippable email-completion gate. A suffix
// that silently stops matching strands placeholder users behind the gate (and
// keeps the gate invisible to accounts it should intercept); a predicate that
// matches more than the backend's closed suffix list would trap users whose
// real mailbox merely resembles a placeholder. Both directions are pinned
// here in lockstep with the backend unit tests.
describe('isPlaceholderEmail', () => {
  it('recognizes every known placeholder suffix', () => {
    expect(isPlaceholderEmail('sub001@apple.placeholder')).toBe(true)
    expect(isPlaceholderEmail('union-id@wechat.placeholder')).toBe(true)
    expect(isPlaceholderEmail('fb-id@facebook.placeholder')).toBe(true)
  })

  it('tolerates case differences and surrounding whitespace', () => {
    expect(isPlaceholderEmail('  Mixed@Apple.Placeholder ')).toBe(true)
  })

  it('does not intercept real mailboxes or placeholder look-alikes', () => {
    expect(isPlaceholderEmail('user@example.com')).toBe(false)
    expect(isPlaceholderEmail('user@apple.placeholder.example.com')).toBe(false)
    expect(isPlaceholderEmail('user@placeholder')).toBe(false)
    expect(isPlaceholderEmail('user@xplaceholder')).toBe(false)
  })

  it('treats missing emails as non-placeholder', () => {
    expect(isPlaceholderEmail(null)).toBe(false)
    expect(isPlaceholderEmail(undefined)).toBe(false)
    expect(isPlaceholderEmail('')).toBe(false)
  })
})
