import { describe, expect, it, afterEach } from 'vitest'
import { getSafeRedirectPath, validateRedirectPath } from '../auth-constants'

describe('validateRedirectPath', () => {
  const originalLocation = window.location

  function mockLocation(url: string) {
    Object.defineProperty(window, 'location', {
      value: new URL(url),
      writable: true,
      configurable: true,
    })
  }

  afterEach(() => {
    Object.defineProperty(window, 'location', {
      value: originalLocation,
      writable: true,
      configurable: true,
    })
  })

  it('allows relative whitelisted paths and rejects protocol-relative or backslash paths', () => {
    expect(validateRedirectPath(undefined)).toBe(true)
    expect(validateRedirectPath('/')).toBe(true)
    expect(validateRedirectPath('/user/profile')).toBe(true)
    expect(validateRedirectPath('/manage/users')).toBe(true)
    expect(validateRedirectPath('//evil.example/manage')).toBe(false)
    expect(validateRedirectPath('\\evil.example')).toBe(false)
    expect(validateRedirectPath('/unlisted')).toBe(false)
  })

  it('blocks same-host http:// scheme downgrade when running on https://', () => {
    mockLocation('https://auth.example.com/admin/auth/login')

    expect(validateRedirectPath('https://auth.example.com/manage')).toBe(true)
    expect(validateRedirectPath('http://auth.example.com/manage')).toBe(false)
    expect(validateRedirectPath('https://auth.example.com:8443/manage')).toBe(false)
    expect(validateRedirectPath('https://evil.example.com/manage')).toBe(false)
    expect(getSafeRedirectPath('http://auth.example.com/manage', '/user/profile')).toBe(
      '/user/profile'
    )
  })

  it('allows same-origin http:// during local development', () => {
    mockLocation('http://localhost:3000/admin/auth/login')

    expect(validateRedirectPath('http://localhost:3000/manage')).toBe(true)
    expect(validateRedirectPath('http://localhost:8080/manage')).toBe(false)
  })
})

it('preserves the SAML transaction only for the exact continuation route', () => {
  const path = '/auth/saml-continue?tx=abcdef'
  expect(getSafeRedirectPath(path)).toBe(path)
  expect(validateRedirectPath('/auth/saml-continue-evil?tx=abcdef')).toBe(false)
  expect(validateRedirectPath('//outside.test/auth/saml-continue?tx=abcdef')).toBe(false)
})
