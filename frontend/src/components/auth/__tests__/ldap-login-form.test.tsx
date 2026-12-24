// resolveLdapLoginError contract: 503/429 use dedicated localized keys; 401 passes
// the backend anti-enumeration message through verbatim.

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'

vi.mock('@/paraglide/messages', () => ({
  m: new Proxy({}, { get: (_target: unknown, prop: string) => () => `[${prop}]` }),
}))

// auth-utils pulls the auth-service/SDK chain; sever the heavy imports.
vi.mock('@/lib/auth-service', () => ({
  performLogin: vi.fn(),
  fetchAuthData: vi.fn(),
  performLogout: vi.fn(),
  performPkceTokenExchange: vi.fn(),
  switchFirstPartyClient: vi.fn(),
  ClientSwitchError: class ClientSwitchError extends Error {
    constructor(public readonly status: number) {
      super('Client switch failed')
    }
  },
}))

vi.mock('@/stores/auth-store', () => ({
  useAuthStore: {
    getState: vi.fn(),
  },
  clearAuthStorage: vi.fn(),
}))

vi.mock('@/lib/herald-client', () => ({
  ensureHeraldClient: vi.fn(),
  getActiveHeraldClient: vi.fn(() => null),
  applyTokenSet: vi.fn(),
  bindHeraldClientId: vi.fn(),
  runTokenSwitch: vi.fn(),
}))

vi.mock('../turnstile-widget', () => ({
  TurnstileWidget: () => <div data-testid="turnstile-widget-mock" />,
}))

vi.mock('@/components/legal/AgreementLinks', () => ({
  AgreementLinks: () => <div data-testid="agreement-links-mock" />,
}))

import { LdapLoginForm } from '../ldap-login-form'
import { resolveLdapLoginError } from '@/lib/auth-utils'
import { HeraldError } from 'herald-auth-web'

const defaultProps = {
  realmId: 'corp',
  legalConsentEnabled: true,
  isPending: false,
  onSubmit: vi.fn(),
  onBack: vi.fn(),
}

describe('LdapLoginForm', () => {
  beforeEach(() => {
    defaultProps.onSubmit.mockClear()
    defaultProps.onBack.mockClear()
  })

  it('GIVEN a cleared username WHEN the field revalidates THEN the required error shows', async () => {
    const screen = render(<LdapLoginForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('ldap-username-input'), 'j')
    await userEvent.clear(screen.getByTestId('ldap-username-input'))

    expect(await screen.findByText('[auth.ldap.username_required]')).toBeInTheDocument()
  })

  it('GIVEN a cleared password WHEN the field revalidates THEN the required error shows', async () => {
    const screen = render(<LdapLoginForm {...defaultProps} />)

    await userEvent.type(screen.getByTestId('ldap-password-input'), 'p')
    await userEvent.clear(screen.getByTestId('ldap-password-input'))

    expect(await screen.findByText('[auth.ldap.password_required]')).toBeInTheDocument()
  })

  it('GIVEN the Client App enables Turnstile WHEN rendering THEN the widget is shown', () => {
    const screen = render(
      <LdapLoginForm {...defaultProps} turnstileStatus={{ enabled: true, siteKey: 'site-key' }} />
    )

    expect(screen.getByTestId('turnstile-widget-mock')).toBeInTheDocument()
  })

  it('GIVEN Turnstile is not enabled WHEN rendering THEN no widget is shown', () => {
    const screen = render(<LdapLoginForm {...defaultProps} turnstileStatus={{ enabled: false }} />)

    expect(screen.queryByTestId('turnstile-widget-mock')).not.toBeInTheDocument()
  })

  it('GIVEN the user taps back WHEN on the LDAP form THEN the route returns to the password form', async () => {
    const screen = render(<LdapLoginForm {...defaultProps} />)

    await userEvent.click(screen.getByTestId('ldap-back-button'))

    expect(defaultProps.onBack).toHaveBeenCalledTimes(1)
  })

  it('GIVEN incomplete OAuth params WHEN rendering THEN submit is blocked (same guard as the password form)', () => {
    const screen = render(<LdapLoginForm {...defaultProps} hasPartialOAuth={true} />)

    expect(screen.getByTestId('ldap-submit-button')).toBeDisabled()
  })

  // 内部部署模式：登录即同意声明必须与密码表单同样消失（后端已不记录登录同意）。
  it('GIVEN the realm disabled legal consent WHEN rendering THEN the consent statement is hidden', () => {
    const screen = render(<LdapLoginForm {...defaultProps} legalConsentEnabled={false} />)

    expect(screen.queryByTestId('ldap-consent-statement')).not.toBeInTheDocument()
  })

  it('GIVEN legal consent is enabled WHEN rendering THEN the consent statement shows', () => {
    const screen = render(<LdapLoginForm {...defaultProps} />)

    expect(screen.getByTestId('ldap-consent-statement')).toBeInTheDocument()
  })
})

describe('resolveLdapLoginError (submit-boundary error mapping)', () => {
  it('maps a 503 directory outage to the dedicated unavailable key', () => {
    expect(
      resolveLdapLoginError({ status: 503, code: 'service_unavailable', message: 'boom' })
    ).toBe('[auth.ldap.unavailable]')
  })

  it('maps a 429 rate limit to the dedicated key', () => {
    expect(resolveLdapLoginError({ status: 429, message: 'Too many requests' })).toBe(
      '[auth.ldap.rate_limited]'
    )
  })

  it('passes the backend 401 message through verbatim (anti-enumeration copy)', () => {
    // The 401 body IS the user-facing anti-enumeration text; the mapping must not reword it.
    expect(resolveLdapLoginError({ status: 401, message: 'invalid credentials' })).toBe(
      'invalid credentials'
    )
  })

  it('passes plain Error instances through', () => {
    expect(resolveLdapLoginError(new Error('network down'))).toBe('network down')
  })

  // herald-auth-web rejects with HeraldError (an Error subclass carrying status);
  // a mapping reading status off plain objects misses it and shows raw English text.
  it('maps SDK HeraldError instances (Error subclass with status) to the dedicated keys', () => {
    expect(
      resolveLdapLoginError(
        new HeraldError({ kind: 'api', status: 503, message: 'Upstream service unavailable' })
      )
    ).toBe('[auth.ldap.unavailable]')
    expect(
      resolveLdapLoginError(
        new HeraldError({ kind: 'rate-limited', status: 429, message: 'slow down' })
      )
    ).toBe('[auth.ldap.rate_limited]')
  })
})
