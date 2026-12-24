// Drill-in contract: clicking a role reveals its description and granted permissions,
// fetched lazily — only on expand.
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { renderWithProviders } from '@/test/utils/render'
import { server } from '@/test/mocks/server'
import { UserDetailPage } from '../user-detail-page'
import type {
  EffectivePermission,
  UserResponse,
  UserRoleDetail,
  UserSessionResponse,
} from '@/lib/api-generated'

const mockNavigate = vi.fn()
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => mockNavigate,
}))

vi.mock('@/hooks/use-permission', () => ({
  usePermission: () => ({ hasPermission: () => true }),
}))

const API_BASE_URL = 'http://localhost:3000'

const user: UserResponse = {
  id: 'u1',
  email: 'alice@example.com',
  nickname: 'Alice',
  status: 'normal',
  realmId: 'r1',
  createdAt: '2026-07-01T09:00:00Z',
  roles: [],
}

const role: UserRoleDetail = {
  id: 'role-1',
  name: 'Editor',
  description: 'Can edit content',
  source: 'manual',
}

const effectivePermissions: EffectivePermission[] = [
  {
    name: 'users.view',
    resource: 'users',
    action: 'view',
    description: 'View user list and details',
    source: 'role',
    source_name: 'Editor',
    sources: [
      { source: 'role', roleId: 'role-1', roleName: 'Editor' },
      { source: 'direct', roleId: null, roleName: null },
    ],
  },
  {
    name: 'billing.view',
    resource: 'billing',
    action: 'view',
    description: 'Inspect invoices and subscriptions',
    source: 'role',
    source_name: 'Billing Auditor',
    sources: [{ source: 'role', roleId: 'role-2', roleName: 'Billing Auditor' }],
  },
]

const sessions: UserSessionResponse[] = [
  {
    familyId: 'f1',
    clientAppId: 'c1',
    clientAppName: 'Web App',
    clientIp: '203.0.113.7',
    userAgent: 'Mozilla/5.0 (Test)',
    createdAt: '2026-07-01T09:00:00Z',
    credentialClass: 'first_party',
    absoluteExpiresAt: '2026-08-01T09:00:00Z',
  },
]

let effectivePermissionsFetchCount = 0

beforeEach(() => {
  // Realm-prefixed URL: the prefix-less mirror needs custom-domain host resolution, unavailable under jsdom.
  window.history.replaceState({}, '', '/r1/manage/users/u1')
  effectivePermissionsFetchCount = 0
  server.use(
    http.get(`${API_BASE_URL}/api/users/u1`, () => HttpResponse.json(user)),
    http.get(`${API_BASE_URL}/api/users/u1/roles`, () => HttpResponse.json({ roles: [role] })),
    http.get(`${API_BASE_URL}/api/users/u1/sessions`, () => HttpResponse.json(sessions)),
    http.get(`${API_BASE_URL}/api/users/u1/effective-permissions`, () => {
      effectivePermissionsFetchCount += 1
      return HttpResponse.json({ permissions: effectivePermissions })
    })
  )
})

describe('UserDetailPage — read-only aggregation', () => {
  it('renders basic info, keeps effective permissions collapsed by default with max-height scroll on expand, and shows active sessions', async () => {
    renderWithProviders(<UserDetailPage />)

    expect(await screen.findByTestId('user-detail-email')).toHaveTextContent('alice@example.com')
    expect(screen.getByTestId('user-detail-nickname')).toHaveTextContent('Alice')

    expect(await screen.findByTestId('user-detail-effective-permissions-count')).toHaveTextContent(
      '2'
    )
    expect(screen.queryByTestId('user-detail-effective-permissions-table')).not.toBeInTheDocument()

    const userAct = userEvent.setup()
    await userAct.click(screen.getByTestId('user-detail-effective-permissions-trigger'))

    const scrollContainer = await screen.findByTestId('user-detail-effective-permissions-scroll')
    expect(scrollContainer.className).toContain('max-h-96')
    expect(scrollContainer.className).toContain('overflow-y-auto')

    const usersViewRow = screen.getByTestId('effective-permission-row-users-view')
    expect(usersViewRow).toHaveTextContent('users.view')
    expect(usersViewRow).toHaveTextContent('View user list and details')
    expect(usersViewRow).toHaveTextContent('Editor')
    expect(usersViewRow.querySelector('code')).toHaveTextContent('users.view')

    const billingViewRow = screen.getByTestId('effective-permission-row-billing-view')
    expect(billingViewRow).toHaveTextContent('Inspect invoices and subscriptions')
    expect(billingViewRow).toHaveTextContent('Billing Auditor')

    await userAct.type(screen.getByTestId('user-detail-effective-permissions-search'), 'invoices')
    expect(screen.queryByTestId('effective-permission-row-users-view')).not.toBeInTheDocument()
    expect(screen.getByTestId('effective-permission-row-billing-view')).toBeInTheDocument()

    expect(await screen.findByTestId('user-detail-sessions-table')).toBeInTheDocument()
    expect(screen.getByText('Web App')).toBeInTheDocument()
  })

  it('expanding a role reveals only its description without duplicating permissions', async () => {
    renderWithProviders(<UserDetailPage />)

    const trigger = await screen.findByTestId('user-detail-role-role-1-trigger')
    await userEvent.setup().click(trigger)

    const roleContent = await screen.findByTestId('user-detail-role-role-1-content')
    expect(roleContent).toHaveTextContent('Can edit content')
    expect(roleContent).not.toHaveTextContent('users.view')
    expect(effectivePermissionsFetchCount).toBe(1)
  })
})
