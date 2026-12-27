import { describe, it, expect } from 'vitest'
import { appleConfigSchema } from '../apple-config'

// WHY: Apple policy (upstream app-store-server-library 6.0+) refuses to verify
// production receipts without the app's numeric Apple ID — the backend
// fail-closes on a missing key, so the form must catch it before submission.
describe('appleConfigSchema appAppleId (Apple policy, production)', () => {
  const base = {
    bundleId: 'com.example.app',
    issuerId: 'issuer',
    keyId: 'KEYID',
    privateKeyP8: '',
  }

  it('rejects an empty appAppleId when environment is production', () => {
    const result = appleConfigSchema.safeParse({
      ...base,
      environment: 'production',
      appAppleId: '',
    })

    expect(result.success).toBe(false)
    if (!result.success) {
      expect(result.error.issues.some((issue) => issue.path[0] === 'appAppleId')).toBe(true)
    }
  })

  it('rejects a non-numeric appAppleId when environment is production', () => {
    const result = appleConfigSchema.safeParse({
      ...base,
      environment: 'production',
      appAppleId: 'com.example.app',
    })

    expect(result.success).toBe(false)
  })

  it('accepts a numeric appAppleId when environment is production', () => {
    const result = appleConfigSchema.safeParse({
      ...base,
      environment: 'production',
      appAppleId: '1234567890',
    })

    expect(result.success).toBe(true)
  })

  it('allows an empty appAppleId when environment is sandbox (sandbox never consults it)', () => {
    const result = appleConfigSchema.safeParse({
      ...base,
      environment: 'sandbox',
      appAppleId: '',
    })

    expect(result.success).toBe(true)
  })

  it('defaults appAppleId to empty string (sandbox-friendly default input)', () => {
    const result = appleConfigSchema.safeParse({
      ...base,
      environment: 'sandbox',
    })

    expect(result.success).toBe(true)
    if (result.success) {
      expect(result.data.appAppleId).toBe('')
    }
  })
})
