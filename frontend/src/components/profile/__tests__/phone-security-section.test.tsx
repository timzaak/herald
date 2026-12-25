import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'

// PhoneSecuritySection gating (US-SP-007) contracts: a disabled app resolving the
// 403 to `null` (or ANY error) renders NOTHING (fail-closed — no masked number,
// binding state or card skeleton may leak); `bind_only` still allows first-party
// binding; a bound number with management unavailable stays a read-only card.

let mockUserPhoneStatus:
  | {
      bound: boolean
      maskedPhone?: string | null
      phoneLoginEnabled: boolean
      smsConfigured: boolean
      bindAllowed: boolean
    }
  | null
  | 'error' = null

vi.mock('@/data/query-options', () => ({
  queryKeys: { userPhoneStatus: () => ['user-phone-status'] },
  userPhoneStatusQueryOptions: {
    queryKey: ['user-phone-status'],
    queryFn: async () => {
      if (mockUserPhoneStatus === 'error') {
        throw Object.assign(new Error('network'), { status: 500 })
      }
      return mockUserPhoneStatus
    },
  },
}))

vi.mock('@/components/profile/change-phone-dialog', () => ({
  ChangePhoneDialog: () => <div data-testid="change-phone-dialog-mounted" />,
}))
vi.mock('@/components/profile/phone-unbind-dialog', () => ({
  PhoneUnbindDialog: () => <div data-testid="phone-unbind-dialog-mounted" />,
}))

import { PhoneSecuritySection } from '../phone-security-section'
import { renderWithProviders } from '@/test/utils/render'

function renderSection() {
  return renderWithProviders(<PhoneSecuritySection />)
}

describe('PhoneSecuritySection', () => {
  beforeEach(() => {
    mockUserPhoneStatus = null
  })

  it('GIVEN the client app disables phone (403 resolved to null) THEN renders nothing (zero exposure)', async () => {
    // WHY: no masked number / binding state / card skeleton may leak for a
    // disabled app — the fail-closed contract depends on this.
    mockUserPhoneStatus = null
    const { container } = renderSection()

    await waitFor(() => {
      expect(screen.queryByTestId('phone-status-card')).not.toBeInTheDocument()
    })
    expect(screen.queryByTestId('phone-bound-value')).not.toBeInTheDocument()
    expect(container).toBeEmptyDOMElement()
  })

  it('GIVEN a query error THEN renders nothing (fail-closed)', async () => {
    mockUserPhoneStatus = 'error'
    const { container } = renderSection()

    await waitFor(() => {
      expect(screen.queryByTestId('phone-status-card')).not.toBeInTheDocument()
    })
    expect(container).toBeEmptyDOMElement()
  })

  it('GIVEN bind_only with SMS configured and no bound number THEN renders the card with the bind entry', async () => {
    // WHY: bind_only allows first-party binding even though the login entries
    // are hidden elsewhere.
    mockUserPhoneStatus = {
      bound: false,
      phoneLoginEnabled: false,
      smsConfigured: true,
      bindAllowed: true,
    }
    renderSection()

    expect(await screen.findByTestId('phone-status-card')).toBeInTheDocument()
    expect(screen.getByTestId('phone-bind-button')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-unbind-button')).not.toBeInTheDocument()
  })

  it('GIVEN a bound number with bindAllowed THEN renders rebind and unbind entries with the masked number', async () => {
    mockUserPhoneStatus = {
      bound: true,
      maskedPhone: '138****8000',
      phoneLoginEnabled: true,
      smsConfigured: true,
      bindAllowed: true,
    }
    renderSection()

    expect(await screen.findByTestId('phone-status-card')).toBeInTheDocument()
    expect(screen.getByTestId('phone-bound-value')).toHaveTextContent('138****8000')
    expect(screen.getByTestId('phone-bind-button')).toBeInTheDocument()
    expect(screen.getByTestId('phone-unbind-button')).toBeInTheDocument()
  })

  it('GIVEN a bound number with management unavailable THEN the read-only retained card shows without action buttons', async () => {
    mockUserPhoneStatus = {
      bound: true,
      maskedPhone: '138****8000',
      phoneLoginEnabled: false,
      smsConfigured: false,
      bindAllowed: false,
    }
    renderSection()

    expect(await screen.findByTestId('phone-status-card')).toBeInTheDocument()
    expect(screen.getByTestId('phone-bound-value')).toBeInTheDocument()
    expect(screen.getByTestId('phone-disabled-note')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-bind-button')).not.toBeInTheDocument()
    expect(screen.queryByTestId('phone-unbind-button')).not.toBeInTheDocument()
  })
})
