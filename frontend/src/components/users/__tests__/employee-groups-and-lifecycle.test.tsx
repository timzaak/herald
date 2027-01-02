import { it, expect, vi, beforeEach } from 'vitest'
import { fireEvent, screen, waitFor, within } from '@testing-library/react'
import { renderWithProviders } from '@/test/utils/render'
import { EmployeeGroupsPage } from '../employee-groups-page'
import { EmployeeGroupDetailPage } from '../employee-group-detail-page'
import { UserIdentityCenterSections } from '../user-identity-center-sections'
import { UserRestoreConfirmDialog } from '../user-restore-confirm-dialog'

const api = vi.hoisted(() => ({
  listEmployeeGroups: vi.fn(),
  createEmployeeGroup: vi.fn(),
  updateEmployeeGroup: vi.fn(),
  deleteEmployeeGroup: vi.fn(),
  getEmployeeGroup: vi.fn(),
  listGroupAppAssignments: vi.fn(),
  removeEmployeeGroupMember: vi.fn(),
  addEmployeeGroupMembers: vi.fn(),
  listUsers2: vi.fn(),
  listUserGroups: vi.fn(),
  listUserAppAssignments: vi.fn(),
  getUserOffboardingSummary: vi.fn(),
  retryScimProvisioningLink: vi.fn(),
  getUserRestorePreview: vi.fn(),
  confirmUserRestore: vi.fn(),
}))
vi.mock('@/lib/api-generated', () => api)
let permissions: string[]
vi.mock('@/hooks/use-permission', () => ({
  usePermission: () => ({ hasPermission: (p: string) => permissions.includes(p) }),
}))
vi.mock('@tanstack/react-router', async (original) => ({
  ...(await original<typeof import('@tanstack/react-router')>()),
  useNavigate: () => vi.fn(),
  useBlocker: () => ({ status: 'idle' }),
}))
vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmId: () => 'acme',
  useResolvedRealmContext: () => ({ realmId: 'acme' }),
  realmPath: (_: unknown, path: string) => '/acme' + path,
  useCurrentSearch: () => ({}),
  useLastPathSegment: () => 'g',
}))
const group = { name: 'Engineering', id: 'g', memberCount: 1, assignedAppCount: 2 }
const preview = {
  email: 'employee@test',
  userId: 'employee',
  currentStatus: 'forbidden' as const,
  requiresConfirmation: true,
  previewVersion: 'v1',
  retainedApps: [],
}
beforeEach(() => {
  vi.clearAllMocks()
  permissions = ['users.view', 'users.manage']
  api.listEmployeeGroups.mockResolvedValue({ data: { items: [group], total: 1, pageSize: 20 } })
  api.getEmployeeGroup.mockResolvedValue({
    data: {
      group,
      members: [{ userId: 'one', email: 'member@test', status: 'normal' }],
      totalMembers: 1,
      pageSize: 20,
    },
  })
  api.listUserGroups.mockResolvedValue({ data: [group] })
})
it('checks affected members and assignments before deleting a group', async () => {
  api.deleteEmployeeGroup.mockResolvedValue({ data: undefined })
  renderWithProviders(<EmployeeGroupsPage />)
  expect(await screen.findByText('Engineering')).toHaveAttribute(
    'href',
    '/acme/manage/employee-groups/g'
  )
  fireEvent.click(screen.getByText('Delete group'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Assignments 2')
  expect(screen.getByRole('alertdialog')).toHaveTextContent('revokes Herald sessions')
  expect(api.listGroupAppAssignments).not.toHaveBeenCalled()
  expect(api.deleteEmployeeGroup).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() =>
    expect(api.deleteEmployeeGroup).toHaveBeenCalledWith({ path: { groupId: 'g' } })
  )
})
const assignedApps = [
  { assignmentId: 'a', clientId: 'wiki', clientName: 'Wiki', assignmentRequired: false },
  {
    assignmentId: 'b',
    clientId: 'hr',
    clientName: 'Payroll',
    assignmentRequired: true,
    outboundScimEnabled: true,
  },
]

it.each([EmployeeGroupsPage, EmployeeGroupDetailPage])(
  'distinguishes portal visibility from managed session loss before deleting from %s',
  async (Page) => {
    permissions.push('clients.view')
    api.listGroupAppAssignments.mockResolvedValue({ data: assignedApps })
    renderWithProviders(<Page />)
    fireEvent.click(await screen.findByText('Delete group'))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('Wiki (wiki) · Access is unrestricted')
    expect(dialog).toHaveTextContent(
      /Payroll \(hr\).*Herald sessions for this app are revoked.*Downstream account deactivation starts/
    )
    fireEvent.click(within(dialog).getByText('Cancel'))
    expect(api.deleteEmployeeGroup).not.toHaveBeenCalled()
  }
)

it('requires a successful impact read before allowing deletion and avoids SCIM warnings for local access', async () => {
  permissions.push('clients.view')
  api.listGroupAppAssignments
    .mockResolvedValueOnce({ error: { status: 503 } })
    .mockResolvedValueOnce({
      data: [{ ...assignedApps[1], outboundScimEnabled: false }],
    })
  renderWithProviders(<EmployeeGroupsPage />)
  const remove = await screen.findByText('Delete group')
  expect(api.listGroupAppAssignments).not.toHaveBeenCalled()
  fireEvent.click(remove)
  const alert = await screen.findByRole('alert')
  expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
  expect(api.deleteEmployeeGroup).not.toHaveBeenCalled()
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }))
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog).toHaveTextContent('Assignments 1')
  expect(dialog).toHaveTextContent('Herald sessions for this app are revoked. SCIM is off.')
  expect(dialog).not.toHaveTextContent('deactivation starts')
})
it('keeps a duplicate group name editable instead of discarding it', async () => {
  api.createEmployeeGroup.mockResolvedValue({ error: { code: 'EIC_GROUP_NAME_CONFLICT' } })
  renderWithProviders(<EmployeeGroupsPage />)
  fireEvent.click(screen.getByText('Create group'))
  const dialog = within(screen.getByRole('dialog'))
  const name = dialog.getByLabelText('Group name')
  fireEvent.change(name, { target: { value: 'Engineering' } })
  fireEvent.click(dialog.getByText('Save'))
  expect(await dialog.findByRole('alert')).toHaveTextContent(/different group name/)
  expect(name).toHaveValue('Engineering')
})
it('updates the selected group only', async () => {
  api.updateEmployeeGroup.mockResolvedValue({ data: group })
  renderWithProviders(<EmployeeGroupsPage />)
  fireEvent.click(await screen.findByText('Edit'))
  const dialog = within(screen.getByRole('dialog'))
  fireEvent.change(dialog.getByLabelText('Group name'), { target: { value: 'Legal' } })
  fireEvent.click(dialog.getByText('Save'))
  await waitFor(() =>
    expect(api.updateEmployeeGroup).toHaveBeenCalledWith({
      path: { groupId: 'g' },
      body: { name: 'Legal', description: '' },
    })
  )
})
it('allows member removal without leaking the assigned applications to user-only administrators', async () => {
  api.removeEmployeeGroupMember.mockResolvedValue({})
  renderWithProviders(<EmployeeGroupDetailPage />)
  expect(await screen.findByText('member@test')).toHaveAttribute('href', '/acme/manage/users/one')
  fireEvent.click(await screen.findByText('Remove member'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('member@test')
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() =>
    expect(api.removeEmployeeGroupMember).toHaveBeenCalledWith({
      path: { groupId: 'g', userId: 'one' },
    })
  )
  expect(api.listGroupAppAssignments).not.toHaveBeenCalled()
})
it('never queries app or offboarding data without clients.view', async () => {
  renderWithProviders(<UserIdentityCenterSections userId="employee" email={preview.email} />)
  expect(await screen.findByText('Engineering')).toBeVisible()
  expect(api.listUserAppAssignments).not.toHaveBeenCalled()
  expect(api.getUserOffboardingSummary).not.toHaveBeenCalled()
})
it('separates revoked sessions from downstream accounts and retries only the failed row', async () => {
  permissions = ['users.view', 'clients.view', 'clients.manage']
  api.listUserAppAssignments.mockResolvedValue({ data: { apps: [] } })
  api.getUserOffboardingSummary.mockResolvedValue({
    data: {
      heraldSessionsRevoked: true,
      userStatus: 'forbidden',
      apps: [false, true].map((canRetry) => ({
        canRetry,
        clientAppId: canRetry ? 'failed' : 'done',
        clientName: canRetry ? 'Payroll' : 'Calendar',
        scimLinkId: 'link',
        downstreamAccountStatus: canRetry ? 'deactivate_failed' : 'deactivated',
        heraldAccessStatus: 'blocked',
      })),
    },
  })
  api.retryScimProvisioningLink.mockResolvedValue({ data: {} })
  renderWithProviders(<UserIdentityCenterSections userId="employee" email={preview.email} />)
  fireEvent.click(await screen.findByText('Retry deactivation'))
  expect(screen.getByText(/Herald sessions revoked/)).toBeInTheDocument()
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Payroll')
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() =>
    expect(api.retryScimProvisioningLink).toHaveBeenCalledWith({
      path: { clientAppId: 'failed', linkId: 'link' },
    })
  )
  expect(api.retryScimProvisioningLink).toHaveBeenCalledOnce()
})
it('cancel leaves a disabled user unchanged', () => {
  const close = vi.fn()
  renderWithProviders(
    <UserRestoreConfirmDialog preview={preview} realmId="acme" close={close} saved={vi.fn()} />
  )
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(close).toHaveBeenCalledOnce()
  expect(api.confirmUserRestore).not.toHaveBeenCalled()
})
it('requires another explicit confirmation after a stale restore preview', async () => {
  api.confirmUserRestore
    .mockResolvedValueOnce({ error: { code: 'EIC_RESTORE_CONFIRMATION_REQUIRED' } })
    .mockResolvedValue({ data: { immediateReadyAppCount: 0, scimReactivatingAppCount: 1 } })
  api.getUserRestorePreview.mockResolvedValue({
    data: {
      ...preview,
      previewVersion: 'v2',
      retainedApps: [
        {
          clientAppId: 'app',
          clientName: 'Payroll',
          sources: [{ groupName: 'New team' }],
          restoreAction: 'scim_reactivate_required',
        },
      ],
    },
  })
  const saved = vi.fn()
  renderWithProviders(
    <UserRestoreConfirmDialog preview={preview} realmId="acme" close={vi.fn()} saved={saved} />
  )
  fireEvent.click(screen.getByRole('button', { name: 'Restore account' }))
  expect(await screen.findByText(/New team/)).toBeVisible()
  expect(api.confirmUserRestore).toHaveBeenCalledOnce()
  fireEvent.click(screen.getByRole('button', { name: 'Restore account' }))
  await waitFor(() => expect(saved).toHaveBeenCalledOnce())
  expect(api.confirmUserRestore).toHaveBeenLastCalledWith({
    path: { userId: 'employee' },
    body: expect.objectContaining({ confirmed: true, previewVersion: 'v2' }),
  })
})
it('keeps an unsaved group after cancelling dismissal', async () => {
  renderWithProviders(<EmployeeGroupsPage />)
  fireEvent.click(screen.getByText('Create group'))
  const input = within(screen.getByRole('dialog')).getByLabelText('Group name')
  fireEvent.change(input, { target: { value: 'Operations' } })
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  fireEvent.click(await screen.findByText('Cancel'))
  expect(input).toHaveValue('Operations')
  expect(api.createEmployeeGroup).not.toHaveBeenCalled()
})
it('excludes current members and refreshes only after confirming the intended additions', async () => {
  api.listUsers2.mockResolvedValue({
    data: {
      items: [
        { id: 'one', email: 'member@test' },
        { id: 'two', email: 'new@test' },
      ],
      total: 2,
    },
  })
  api.addEmployeeGroupMembers.mockResolvedValue({ data: { addedCount: 1 } })
  renderWithProviders(<EmployeeGroupDetailPage />)
  fireEvent.click(await screen.findByText('Add members'))
  fireEvent.click(await screen.findByLabelText('new@test'))
  expect(screen.queryByLabelText('member@test')).toBeNull()
  fireEvent.click(screen.getByText('Add members (1)'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('new@test')
  expect(api.addEmployeeGroupMembers).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() => expect(api.getEmployeeGroup).toHaveBeenCalledTimes(2))
  expect(api.addEmployeeGroupMembers).toHaveBeenCalledWith({
    path: { groupId: 'g' },
    body: { userIds: ['two'] },
  })
})
