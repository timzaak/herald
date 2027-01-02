/**
 * @vitest-environment jsdom
 */

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import { ProfileSidebar } from '../profile-sidebar'
import type { ReactNode } from 'react'
import { LocaleProvider } from '@/components/shared/locale-provider'

let featureData = {
  user: {
    pointsVisible: false,
    subscriptionVisible: false,
    invoicesVisible: false,
  },
}
let permissions: string[] = []
let pathname = '/test-realm/user/profile'

vi.mock('@tanstack/react-query', () => ({
  useQuery: () => ({ data: featureData }),
}))

vi.mock('@tanstack/react-router', () => ({
  Link: ({ to, children, ...props }: { to: string; children: ReactNode }) => (
    <a href={to} {...props}>
      {children}
    </a>
  ),
  useLocation: () => ({ pathname }),
}))

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'test-realm',
  usePermissions: () => permissions,
}))

vi.mock('@/lib/auth-utils', () => ({
  logoutFlow: vi.fn(),
}))

vi.mock('@/data/query-options', () => ({
  userFeatureAvailabilityQueryOptions: {
    queryKey: ['user-feature-availability'],
  },
}))

describe('ProfileSidebar', () => {
  beforeEach(() => {
    permissions = []
    pathname = '/test-realm/user/profile'
  })

  it('highlights the Profile item on the /user landing, which renders that section inline', () => {
    pathname = '/test-realm/user/'

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    expect(
      screen
        .getByTestId('profile-menu-apps')
        .compareDocumentPosition(screen.getByTestId('profile-menu-profile')) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy()
    expect(screen.getByTestId('profile-menu-profile')).toHaveClass('font-semibold')
    expect(screen.getByTestId('profile-menu-security')).not.toHaveClass('font-semibold')
  })

  it('shows the explicit admin-console entry only to an eligible administrator', () => {
    permissions = ['dashboard.view']

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    const entry = screen.getByTestId('profile-admin-console-link')
    expect(entry).toHaveAttribute('href', '/test-realm/manage')
    // Label says "Admin Console", not "Dashboard" (the console's landing page name).
    expect(entry).toHaveTextContent('Admin Console')
  })

  it('does not expose the admin dashboard entry without an admin permission', () => {
    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    expect(screen.queryByTestId('profile-admin-console-link')).not.toBeInTheDocument()
  })

  it('shows points and purchase records together when points area is available', () => {
    featureData = {
      user: {
        pointsVisible: true,
        hasWallet: true,
        purchaseVisible: false,
        subscriptionVisible: false,
        invoicesVisible: false,
      },
    }

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    expect(screen.getByTestId('profile-menu-profile')).toBeInTheDocument()
    expect(screen.getByTestId('profile-menu-security')).toBeInTheDocument()
    expect(screen.getByTestId('profile-menu-points')).toBeInTheDocument()
    expect(screen.getByTestId('profile-menu-purchaserecords')).toBeInTheDocument()
    expect(screen.queryByTestId('profile-menu-subscription')).not.toBeInTheDocument()
    expect(screen.queryByTestId('profile-menu-invoices')).not.toBeInTheDocument()
  })

  it('shows the subscription entry when the realm has subscription capability', () => {
    // US-BI-009: an enabled entitlement mapping must expose the my-subscriptions entry.
    featureData = {
      user: {
        pointsVisible: false,
        subscriptionVisible: true,
        invoicesVisible: false,
      },
    }

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    const entry = screen.getByTestId('profile-menu-subscription')
    expect(entry).toBeInTheDocument()
    expect(entry).toHaveAttribute('href', '/test-realm/user/my-subscriptions')
    expect(entry).toHaveTextContent('Subscription')
  })

  it('shows invoices when invoice features are available', () => {
    featureData = {
      user: {
        pointsVisible: false,
        subscriptionVisible: false,
        invoicesVisible: true,
      },
    }

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    expect(screen.getByTestId('profile-menu-invoices')).toBeInTheDocument()
  })

  it('shows purchase records without points in a subscription-only realm', () => {
    featureData = {
      user: {
        pointsVisible: false,
        subscriptionVisible: true,
        invoicesVisible: false,
      },
    }

    render(
      <LocaleProvider>
        <ProfileSidebar />
      </LocaleProvider>
    )

    expect(screen.getByTestId('profile-menu-purchaserecords')).toBeInTheDocument()
    expect(screen.queryByTestId('profile-menu-points')).not.toBeInTheDocument()
    expect(screen.getByTestId('profile-menu-subscription')).toBeInTheDocument()
  })
})
