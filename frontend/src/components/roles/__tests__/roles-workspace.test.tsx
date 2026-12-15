import { describe, it, expect, afterEach, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { RolesWorkspace } from '../roles-workspace'
import type { PermissionResponse, RoleResponse } from '@/lib/api-generated'

const mockPermissions: PermissionResponse[] = [
  {
    id: 'p-users-view',
    name: 'users.view',
    resource: 'users',
    action: 'view',
    description: 'View users',
    realmId: 'admin',
    isBuiltin: true,
  },
  {
    id: 'p-users-manage',
    name: 'users.manage',
    resource: 'users',
    action: 'manage',
    description: 'Manage users',
    realmId: 'admin',
    isBuiltin: true,
  },
  {
    id: 'p-orders-export',
    name: 'orders.export',
    resource: 'orders',
    action: 'export',
    description: 'Export orders',
    realmId: 'admin',
    isBuiltin: false,
  },
]

const rolePermissionMap: Record<string, PermissionResponse[]> = {
  'role-builtin': [mockPermissions[0]],
  'role-custom': [mockPermissions[0]],
}

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'admin',
}))

vi.mock('@/data/query-options', () => ({
  adminPermissionsQueryOptions: () => ({
    queryKey: ['admin-permissions', 'admin'],
    queryFn: async () => mockPermissions,
  }),
  rolePermissionsQueryOptions: (_realmId: string, roleId: string) => ({
    queryKey: ['role-permissions', 'admin', roleId],
    queryFn: async () => rolePermissionMap[roleId] ?? [],
  }),
  queryKeys: {
    rolePermissions: (realmId: string, roleId: string) => ['role-permissions', realmId, roleId],
  },
}))

vi.mock('../edit-role-dialog', () => ({
  EditRoleDialog: () => null,
}))

vi.mock('../delete-role-dialog', () => ({
  DeleteRoleDialog: () => null,
}))

vi.mock('@/components/permissions/create-permission-dialog', () => ({
  CreatePermissionDialog: () => null,
}))

const mockRoles: RoleResponse[] = [
  {
    id: 'role-builtin',
    name: 'admin',
    description: 'Built-in administrator',
    realmId: 'admin',
    clientId: 'admin-web-console',
    isBuiltin: true,
  },
  {
    id: 'role-custom',
    name: 'support',
    description: 'Support team role',
    realmId: 'admin',
    clientId: 'admin-web-console',
    isBuiltin: false,
  },
]

function renderWorkspace(overrides?: {
  canManage?: boolean
  canManagePermissions?: boolean
  canCreatePermissions?: boolean
}) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <RolesWorkspace
        roles={mockRoles}
        isLoading={false}
        error={null}
        canManage={overrides?.canManage ?? true}
        canManagePermissions={overrides?.canManagePermissions ?? true}
        canCreatePermissions={overrides?.canCreatePermissions ?? true}
      />
    </QueryClientProvider>
  )
}

describe('RolesWorkspace', () => {
  afterEach(() => {
    cleanup()
    vi.clearAllMocks()
  })

  it('locks built-in permissions on built-in roles while allowing custom permissions to be toggled', async () => {
    renderWorkspace()

    // First role (admin, builtin) is selected by default
    const builtinChip = await screen.findByTestId('matrix-permission-p-users-view')
    const customChip = screen.getByTestId('matrix-permission-p-orders-export')

    // Built-in permission already assigned to built-in role cannot be removed
    expect(builtinChip).toBeDisabled()
    expect(builtinChip).toHaveAttribute('aria-checked', 'true')

    // Custom permission can be toggled and surfaces the inline save bar
    expect(customChip).toBeEnabled()
    expect(customChip).toHaveAttribute('aria-checked', 'false')
    await userEvent.click(customChip)
    expect(customChip).toHaveAttribute('aria-checked', 'true')
    expect(screen.getByTestId('role-permissions-save-bar')).toBeInTheDocument()

    // Reset reverts the pending change
    await userEvent.click(screen.getByTestId('role-permissions-reset-button'))
    expect(customChip).toHaveAttribute('aria-checked', 'false')
    expect(screen.queryByTestId('role-permissions-save-bar')).not.toBeInTheDocument()
  })

  it('switches roles in the master list and gates delete on custom roles only', async () => {
    renderWorkspace()

    // Built-in role has no delete button
    expect(screen.queryByTestId('role-delete-button-role-builtin')).not.toBeInTheDocument()

    // Select custom role
    await userEvent.click(screen.getByTestId('role-list-item-role-custom'))
    expect(screen.getByTestId('role-delete-button-role-custom')).toBeEnabled()

    // On custom role, built-in permission users.view is NOT locked and can be unchecked
    const usersViewChip = await screen.findByTestId('matrix-permission-p-users-view')
    expect(usersViewChip).toBeEnabled()
  })

  it('disables matrix toggles when caller lacks policies.manage', async () => {
    renderWorkspace({ canManagePermissions: false })

    const customChip = await screen.findByTestId('matrix-permission-p-orders-export')
    expect(customChip).toBeDisabled()
  })
})
