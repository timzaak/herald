/**
 * User detail page — read-only aggregation and role drill-in contract.
 *
 * WHY: the detail page replaces the per-user Roles/Sessions/Permissions
 * dialogs as the viewing surface for one user. Its core value assertion is
 * the drill-in: clicking a role reveals that role's DESCRIPTION and the
 * PERMISSIONS it grants (permissions are no longer a standalone view on the
 * list page), and the permissions are fetched lazily — only on expand.
 *
 * Wiring facts (same conventions as user-sessions-dialog.test.tsx):
 * - `renderWithProviders` wraps in a per-test QueryClientProvider.
 * - MSW handlers use the full `http://localhost:3000` base URL (setup.ts).
 * - `useLastPathSegment`/`useResolvedRealmId` fall back to window.location
 *   outside router context, so the URL is seeded via history.replaceState;
 *   only `useNavigate` needs a router-context mock.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { renderWithProviders } from '@/test/utils/render'
import { server } from '@/test/mocks/server'
import { UserDetailPage } from '../user-detail-page'
import type {
  PermissionResponse,
  UserResponse,
  UserRoleDetail,
  UserSessionResponse,
} from '@/lib/api-generated'

const mockNavigate = vi.fn()
vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => mockNavigate,
}))

// The page gates on users.view before any fetch; the gate itself is covered
// by pattern elsewhere — here we always pass it to reach the content.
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

const rolePermissions: PermissionResponse[] = [
  {
    id: 'p1',
    name: 'users.view',
    resource: 'users',
    action: 'view',
    isBuiltin: true,
    realmId: 'r1',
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

let permissionFetchCount = 0

beforeEach(() => {
  // Realm-prefixed (real-tree) URL: the prefix-less mirror form relies on
  // custom-domain host resolution, which does not run under jsdom.
  window.history.replaceState({}, '', '/r1/manage/users/u1')
  permissionFetchCount = 0
  server.use(
    http.get(`${API_BASE_URL}/api/users/u1`, () => HttpResponse.json(user)),
    http.get(`${API_BASE_URL}/api/users/u1/roles`, () => HttpResponse.json({ roles: [role] })),
    http.get(`${API_BASE_URL}/api/users/u1/sessions`, () => HttpResponse.json(sessions)),
    http.get(`${API_BASE_URL}/api/roles/define/role-1/permissions`, () => {
      permissionFetchCount += 1
      return HttpResponse.json(rolePermissions)
    })
  )
})

describe('UserDetailPage — read-only aggregation', () => {
  it('renders the basic identity info and the active sessions table', async () => {
    renderWithProviders(<UserDetailPage />)

    // Basic info block resolved (suspense query settled).
    expect(await screen.findByTestId('user-detail-email')).toHaveTextContent('alice@example.com')
    expect(screen.getByTestId('user-detail-nickname')).toHaveTextContent('Alice')

    // Sessions render read-only — one row per active session.
    expect(await screen.findByTestId('user-detail-sessions-table')).toBeInTheDocument()
    expect(screen.getByText('Web App')).toBeInTheDocument()
  })

  it('expanding a role reveals its description and granted permissions, fetched lazily', async () => {
    renderWithProviders(<UserDetailPage />)

    const trigger = await screen.findByTestId('user-detail-role-role-1-trigger')

    // Collapsed: the permissions block is unmounted — no eager fetch for a
    // role the admin has not opened.
    expect(screen.queryByTestId('user-detail-role-role-1-permissions')).not.toBeInTheDocument()
    expect(permissionFetchCount).toBe(0)

    await userEvent.setup().click(trigger)

    // The drill-in this page exists for: description + the role's permissions.
    expect(await screen.findByText('Can edit content')).toBeInTheDocument()
    expect(await screen.findByTestId('permission-tag-users-view')).toBeInTheDocument()
    expect(permissionFetchCount).toBe(1)
  })
})
