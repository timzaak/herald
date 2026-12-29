import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { PermissionTable } from '../permission-table'
import type { PermissionResponse } from '@/lib/api-generated'

vi.mock('../edit-permission-dialog', () => ({
  EditPermissionDialog: ({
    open,
    onOpenChange,
  }: {
    open: boolean
    onOpenChange: (open: boolean) => void
  }) => (
    <div data-testid="edit-permission-dialog" style={{ display: open ? 'block' : 'none' }}>
      <button onClick={() => onOpenChange(false)}>Close</button>
    </div>
  ),
}))

vi.mock('../delete-permission-dialog', () => ({
  DeletePermissionDialog: ({
    open,
    onOpenChange,
  }: {
    open: boolean
    onOpenChange: (open: boolean) => void
  }) => (
    <div data-testid="delete-permission-dialog" style={{ display: open ? 'block' : 'none' }}>
      <button onClick={() => onOpenChange(false)}>Close</button>
    </div>
  ),
}))

describe('PermissionTable', () => {
  const mockPermissions: PermissionResponse[] = [
    {
      id: '1',
      name: 'users.view',
      resource: 'users',
      action: 'view',
      description: 'View users',
      realmId: 'realm-1',
      isBuiltin: false,
    },
    {
      id: '2',
      name: 'users.manage',
      resource: 'users',
      action: 'manage',
      description: 'Manage users',
      realmId: 'realm-1',
      isBuiltin: true,
    },
    {
      id: '3',
      name: 'roles.view',
      resource: 'roles',
      action: 'view',
      description: 'View roles',
      realmId: 'realm-1',
      isBuiltin: false,
    },
  ]

  afterEach(() => {
    vi.clearAllMocks()
  })

  it('GIVEN permission table is rendered WHEN user clicks edit button THEN should open edit dialog', async () => {
    render(
      <PermissionTable
        permissions={mockPermissions}
        isLoading={false}
        error={null}
        canManage
        onRetry={vi.fn()}
      />
    )

    const editButton = document.querySelector(
      '[data-testid="permission-edit-button-1"]'
    ) as HTMLElement
    await userEvent.click(editButton)

    const editDialog = document.querySelector('[data-testid="edit-permission-dialog"]')
    expect(editDialog).toBeInTheDocument()
  })

  it('GIVEN custom permission is displayed WHEN user clicks delete button THEN should open delete dialog', async () => {
    render(
      <PermissionTable
        onRetry={vi.fn()}
        permissions={mockPermissions.filter((p) => !p.isBuiltin)}
        isLoading={false}
        error={null}
        canManage
      />
    )

    const deleteButton = document.querySelector(
      '[data-testid="permission-delete-button-1"]'
    ) as HTMLElement
    await userEvent.click(deleteButton)

    const deleteDialog = document.querySelector('[data-testid="delete-permission-dialog"]')
    expect(deleteDialog).toBeInTheDocument()
  })

  it('GIVEN permission is builtin WHEN rendering THEN should not show delete button', async () => {
    render(
      <PermissionTable
        permissions={mockPermissions}
        isLoading={false}
        error={null}
        canManage
        onRetry={vi.fn()}
      />
    )

    const deleteButton = document.querySelector('[data-testid="permission-delete-button-2"]')
    expect(deleteButton).toBeNull()
  })

  it('GIVEN builtin permission WHEN rendering THEN should not show edit button', async () => {
    const screen = render(
      <PermissionTable
        permissions={mockPermissions}
        isLoading={false}
        error={null}
        canManage
        onRetry={vi.fn()}
      />
    )

    expect(screen.queryByTestId('permission-edit-button-2')).toBeNull()
  })

  it('GIVEN custom permission WHEN rendering THEN should enable edit button', async () => {
    const screen = render(
      <PermissionTable
        onRetry={vi.fn()}
        permissions={mockPermissions.filter((p) => !p.isBuiltin)}
        isLoading={false}
        error={null}
        canManage
      />
    )

    const editButton = screen.getByTestId('permission-edit-button-1')
    expect(editButton).toBeEnabled()
  })

  describe('button-level permission gating (permissions.md §6)', () => {
    it('GIVEN view-only access (canManage false) WHEN rendering THEN edit and delete buttons render but are disabled', () => {
      // INTENT (permissions.md §6): view-only admins see the list but every write affordance is inert.
      const screen = render(
        <PermissionTable
          onRetry={vi.fn()}
          permissions={mockPermissions.filter((p) => !p.isBuiltin)}
          isLoading={false}
          error={null}
          canManage={false}
        />
      )

      expect(screen.getByTestId('permission-edit-button-1')).toBeDisabled()
      expect(screen.getByTestId('permission-delete-button-1')).toBeDisabled()
    })

    it('GIVEN manage access WHEN rendering THEN edit and delete buttons are enabled', () => {
      const screen = render(
        <PermissionTable
          onRetry={vi.fn()}
          permissions={mockPermissions.filter((p) => !p.isBuiltin)}
          isLoading={false}
          error={null}
          canManage
        />
      )

      expect(screen.getByTestId('permission-edit-button-1')).toBeEnabled()
      expect(screen.getByTestId('permission-delete-button-1')).toBeEnabled()
    })
  })

  it('GIVEN error is provided WHEN rendering THEN should show error state', async () => {
    const screen = render(
      <PermissionTable
        onRetry={vi.fn()}
        permissions={[]}
        isLoading={false}
        error={new Error('Failed to load')}
        canManage
      />
    )

    expect(
      screen.getByText('Failed to load permissions. Please try again later.')
    ).toBeInTheDocument()
  })

  it('GIVEN permissions array is empty WHEN rendering THEN should show empty state', async () => {
    const screen = render(
      <PermissionTable
        permissions={[]}
        isLoading={false}
        error={null}
        canManage
        onRetry={vi.fn()}
      />
    )

    expect(
      screen.getByText('No permissions found. Add your first permission to get started.')
    ).toBeInTheDocument()
  })

  it('GIVEN table renders WHEN inspecting columns THEN no Actions column header exists', () => {
    // INTENT: no dedicated Actions column (collides semantically with permission `action`).
    render(
      <PermissionTable
        permissions={mockPermissions}
        isLoading={false}
        error={null}
        canManage
        onRetry={vi.fn()}
      />
    )

    const headers = Array.from(document.querySelectorAll('thead th')).map((th) => th.textContent)
    expect(headers).toEqual(['Resource', 'Permissions'])
  })

  describe('resource grouping', () => {
    it('GIVEN permissions across resources WHEN rendering THEN each resource collapses into one compact row with its action chips', () => {
      // INTENT: one compact row per resource keeps a 24+ permission catalog scannable.
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      const usersRow = screen.getByTestId('permission-resource-row-users')
      const rolesRow = screen.getByTestId('permission-resource-row-roles')
      expect(usersRow).toBeInTheDocument()
      expect(rolesRow).toBeInTheDocument()
      expect(document.querySelectorAll('tbody tr')).toHaveLength(2)
      expect(usersRow.textContent).toContain('2')
      expect(rolesRow.textContent).toContain('1')
    })

    it('GIVEN same resource WHEN rendering THEN action chips are sorted alphabetically within the row', () => {
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      const usersRow = screen.getByTestId('permission-resource-row-users')
      const chips = Array.from(usersRow.querySelectorAll('[data-testid^="permission-chip-"]')).map(
        (el) => el.textContent
      )
      expect(chips).toEqual(['manage', 'view'])
    })
  })

  describe('scope filter', () => {
    it('GIVEN custom and builtin permissions WHEN filtering by Custom or Built-in THEN only matching permissions remain', async () => {
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      await userEvent.click(screen.getByTestId('permissions-filter-builtin'))
      expect(screen.getByTestId('permission-chip-2')).toBeInTheDocument()
      expect(screen.queryByTestId('permission-chip-1')).not.toBeInTheDocument()
      expect(screen.queryByTestId('permission-resource-row-roles')).not.toBeInTheDocument()

      await userEvent.click(screen.getByTestId('permissions-filter-custom'))
      expect(screen.getByTestId('permission-chip-1')).toBeInTheDocument()
      expect(screen.getByTestId('permission-chip-3')).toBeInTheDocument()
      expect(screen.queryByTestId('permission-chip-2')).not.toBeInTheDocument()
    })
  })

  describe('search', () => {
    it('GIVEN a search query WHEN typing THEN non-matching resource rows and chips are hidden', async () => {
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      await userEvent.type(screen.getByTestId('permissions-search-input'), 'roles')

      expect(screen.getByTestId('permission-chip-3')).toBeInTheDocument()
      expect(screen.queryByTestId('permission-chip-1')).not.toBeInTheDocument()
      expect(screen.queryByTestId('permission-chip-2')).not.toBeInTheDocument()
      expect(screen.queryByTestId('permission-resource-row-users')).not.toBeInTheDocument()
    })

    it('GIVEN search matches description WHEN searching THEN the matching chip stays visible', async () => {
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      await userEvent.type(screen.getByTestId('permissions-search-input'), 'manage users')

      expect(screen.getByTestId('permission-chip-2')).toBeInTheDocument()
      expect(screen.queryByTestId('permission-chip-1')).not.toBeInTheDocument()
    })

    it('GIVEN search matches nothing WHEN searching THEN shows the no-match state', async () => {
      render(
        <PermissionTable
          permissions={mockPermissions}
          isLoading={false}
          error={null}
          canManage
          onRetry={vi.fn()}
        />
      )

      await userEvent.type(screen.getByTestId('permissions-search-input'), 'nonexistent')

      expect(screen.getByText('No matching permissions')).toBeInTheDocument()
    })
  })
})
