import { UserIdentityCenterSections } from '@/components/users/user-identity-center-sections'
import { it, expect, vi, beforeEach } from 'vitest'
import { screen, fireEvent, waitFor, within } from '@testing-library/react'
import { renderWithProviders } from '@/test/utils/render'
import { ClientAppAssignmentsTab } from '../client-app-assignments-tab'
import { ClientAppSamlSpTab } from '../client-app-saml-sp-tab'
import { ClientAppScimOutboundTab } from '../client-app-scim-outbound-tab'

const api = vi.hoisted(() => ({
  getAppSamlSpConfig: vi.fn(),
  parseSamlSpMetadataXml: vi.fn(),
  upsertAppSamlSpConfig: vi.fn(),
  getAppScimOutboundConfig: vi.fn(),
  upsertAppScimOutboundConfig: vi.fn(),
  listAppScimProvisioningLinks: vi.fn(),
  listAppAssignments: vi.fn(),
  listUsers2: vi.fn(),
  listClientApps: vi.fn(),
  listUserGroups: vi.fn(),
  listUserAppAssignments: vi.fn(),
  getUserOffboardingSummary: vi.fn(),
  listEmployeeGroups: vi.fn(),
  createAppAssignments: vi.fn(),
  deleteAppAssignment: vi.fn(),
  confirmScimConflictLink: vi.fn(),
  cancelScimConflictLink: vi.fn(),
}))
vi.mock('@/lib/api-generated', () => api)
let permissions: string[]
vi.mock('@/hooks/use-permission', () => ({
  usePermission: () => ({ hasPermission: (p: string) => permissions.includes(p) }),
}))
vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmId: () => 'acme',
  useResolvedRealmContext: () => ({ realmId: 'acme' }),
  realmPath: (_: unknown, path: string) => path,
}))
const props = {
  clientAppId: 'app',
  dirty: vi.fn(),
  canManage: true,
  security: vi.fn(),
  assignmentRequired: true,
}
const pem = '-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----'
const remote = {
  remoteId: 'remote-1',
  remoteEmail: 'employee@test',
  remoteUserName: 'remote',
  alreadyLinkedToAnotherUser: false,
}
const link = {
  clientAppId: 'app',
  linkId: 'link',
  heraldEmail: 'local@test',
  canResolveConflict: true,
  conflictSummary: remote,
}
beforeEach(() => {
  vi.clearAllMocks()
  permissions = ['clients.view']
  api.getAppSamlSpConfig.mockResolvedValue({
    data: {
      configured: false,
      signingCertificates: [],
      requestEmail: false,
      requestDisplayName: false,
      enabled: false,
    },
  })
  api.getAppScimOutboundConfig.mockResolvedValue({ data: { configured: false, enabled: false } })
  api.listAppScimProvisioningLinks.mockResolvedValue({
    data: { items: [link], total: 1, pageSize: 20 },
  })
})
it('never requests employee data without both view permissions', async () => {
  renderWithProviders(<ClientAppAssignmentsTab {...props} name="HR" />)
  expect(screen.getByRole('alert')).toHaveTextContent(/both users and apps/)
  expect(api.listAppAssignments).not.toHaveBeenCalled()
})
it('preserves both direct and group sources for the same employee without showing write actions to viewers', async () => {
  permissions.push('users.view')
  api.listAppAssignments.mockResolvedValue({
    data: {
      assignmentRequired: true,
      directAndGroupAssignments: [],
      effectiveEmployees: [
        {
          userId: 'u',
          email: 'a@test',
          sources: [{ assignmentId: 'a' }, { assignmentId: 'b', groupName: 'Team' }],
        },
      ],
    },
  })
  renderWithProviders(<ClientAppAssignmentsTab {...props} name="HR" />)
  expect(await screen.findByText('Direct assignment')).toBeVisible()
  expect(screen.getByText('Team')).toBeVisible()
  expect(screen.queryByText('Add assignments')).toBeNull()
})
it('previews metadata without a write, rejects insecure ACS then confirms the reviewed target', async () => {
  api.parseSamlSpMetadataXml.mockResolvedValue({
    data: {
      spEntityId: 'urn:test',
      candidateAcsUrls: ['https://sp.test/acs'],
      signingCertificates: [{ certificatePem: pem, fingerprintSha256: 'fingerprint' }],
    },
  })
  api.upsertAppSamlSpConfig.mockResolvedValue({ data: {} })
  renderWithProviders(<ClientAppSamlSpTab {...props} />)
  fireEvent.click(await screen.findByText('Import SP metadata'))
  fireEvent.change(screen.getByLabelText('SP XML'), { target: { value: '<xml/>' } })
  fireEvent.click(screen.getByText('Preview XML'))
  fireEvent.click(await screen.findByText('Fill form'))
  const input = screen.getByLabelText('ACS URL')
  expect(input).toHaveValue('https://sp.test/acs')
  fireEvent.change(input, { target: { value: 'http://sp.test' } })
  fireEvent.click(screen.getByText('Save SAML trust'))
  expect(input).toBeInvalid()
  expect(input).toHaveAccessibleDescription(/HTTPS/)
  expect(api.upsertAppSamlSpConfig).not.toHaveBeenCalled()
  fireEvent.change(input, { target: { value: 'https://sp.test/acs' } })
  fireEvent.click(screen.getByText('Save SAML trust'))
  fireEvent.click(await screen.findByRole('button', { name: 'Confirm' }))
  await waitFor(() =>
    expect(api.upsertAppSamlSpConfig).toHaveBeenCalledWith({
      path: { clientAppId: 'app' },
      body: expect.objectContaining({
        spEntityId: 'urn:test',
        acsUrl: 'https://sp.test/acs',
        sourceMetadataXml: '<xml/>',
        spSigningCertificatesPem: [pem],
      }),
    })
  )
})
it('clears only the write-only token on failure and never enables provisioning without the saved gate', async () => {
  api.upsertAppScimOutboundConfig.mockResolvedValue({
    error: { code: 'EIC_SCIM_INVALID_ENDPOINT' },
  })
  renderWithProviders(<ClientAppScimOutboundTab {...props} assignmentRequired={false} />)
  const url = await screen.findByLabelText('SCIM Base URL')
  expect(screen.getByRole('checkbox')).toBeDisabled()
  const token = screen.getByLabelText(/Bearer token/)
  fireEvent.change(url, { target: { value: 'https://one.test/scim' } })
  fireEvent.change(token, { target: { value: 'secret' } })
  fireEvent.click(screen.getByText('Save outbound provisioning'))
  fireEvent.click(await screen.findByText('Confirm'))
  await waitFor(() => expect(token).toHaveValue(''))
  expect(url).toHaveValue('https://one.test/scim')
  expect(url).toBeInvalid()
})
it.each([true, false])(
  'prevents another employee’s account being linked, already linked = %s',
  async (locked) => {
    api.listAppScimProvisioningLinks.mockResolvedValue({
      data: {
        items: [{ ...link, conflictSummary: { ...remote, alreadyLinkedToAnotherUser: locked } }],
        total: 1,
        pageSize: 20,
      },
    })
    api.confirmScimConflictLink.mockResolvedValue({
      error: { code: 'EIC_SCIM_REMOTE_ALREADY_LINKED' },
    })
    renderWithProviders(<ClientAppScimOutboundTab {...props} />)
    fireEvent.click(await screen.findByText('Review account match'))
    const dialog = within(screen.getByRole('dialog'))
    const button = dialog.getByText('Link existing account')
    expect(dialog.getByText('active · —')).toBeVisible()
    if (!locked) {
      fireEvent.click(button)
      expect(screen.getByRole('alertdialog')).toHaveTextContent('App ID · app')
      fireEvent.click(screen.getByText('Cancel'))
      expect(api.confirmScimConflictLink).not.toHaveBeenCalled()
      fireEvent.click(button)
      fireEvent.click(await screen.findByText('Confirm'))
      await waitFor(() =>
        expect(api.confirmScimConflictLink).toHaveBeenCalledWith({
          path: { clientAppId: 'app', linkId: 'link' },
          body: { confirmed: true, expectedRemoteId: 'remote-1' },
        })
      )
    }
    await waitFor(() => expect(button).toBeDisabled())
    expect(api.confirmScimConflictLink).toHaveBeenCalledTimes(locked ? 0 : 1)
  }
)
it('leaves an unverifiable account untouched and never confirms a link', async () => {
  api.cancelScimConflictLink.mockResolvedValue({ data: {} })
  renderWithProviders(<ClientAppScimOutboundTab {...props} />)
  fireEvent.click(await screen.findByText('Review account match'))
  fireEvent.click(screen.getByText(/Cannot verify\. Leave/))
  fireEvent.click(await screen.findByText('Confirm'))
  await waitFor(() =>
    expect(api.cancelScimConflictLink).toHaveBeenCalledWith({
      path: { clientAppId: 'app', linkId: 'link' },
    })
  )
  expect(api.confirmScimConflictLink).not.toHaveBeenCalled()
})
it('retains a sealed credential only at its original endpoint and never forwards a draft to a new target', async () => {
  api.getAppScimOutboundConfig.mockResolvedValue({
    data: {
      configured: true,
      enabled: true,
      baseUrl: 'https://one.test/scim',
      hasBearerToken: true,
    },
  })
  renderWithProviders(<ClientAppScimOutboundTab {...props} />)
  const url = await screen.findByLabelText('SCIM Base URL')
  const save = screen.getByText('Save outbound provisioning')
  fireEvent.click(save)
  fireEvent.click(screen.getByText('Cancel'))
  const token = screen.getByLabelText(/Bearer token/)
  fireEvent.change(token, { target: { value: 'first' } })
  fireEvent.change(url, { target: { value: 'https://two.test/scim' } })
  expect(token).toHaveValue('')
  fireEvent.click(save)
  expect(screen.getByText('Enter a new bearer token.')).toBeVisible()
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(api.upsertAppScimOutboundConfig).not.toHaveBeenCalled()
  fireEvent.change(token, { target: { value: 'second' } })
  fireEvent.click(save)
  expect(screen.getByRole('alertdialog')).toHaveTextContent('two.test')
  fireEvent.click(screen.getByText('Cancel'))
  expect(api.upsertAppScimOutboundConfig).not.toHaveBeenCalled()
})
const assignments = {
  outboundScimEnabled: true,
  assignmentRequired: true,
  directAndGroupAssignments: [
    { principalType: 'user', userId: 'u', userEmail: 'assigned@test', assignmentId: 'direct' },
  ],
  effectiveEmployees: [
    { userId: 'u', email: 'assigned@test', sources: [{ assignmentId: 'direct' }] },
  ],
}
it.each(['users.manage', 'clients.manage'])(
  'cannot grant or remove with only %s',
  async (permission) => {
    permissions.push('users.view', permission)
    api.listAppAssignments.mockResolvedValue({ data: assignments })
    renderWithProviders(<ClientAppAssignmentsTab {...props} name="Payroll" />)
    await screen.findByText('Direct assignment')
    expect(screen.queryByText('Add assignments')).toBeNull()
    expect(screen.queryByText('Remove assignment')).toBeNull()
  }
)
it('reviews employees and group reach separately, then refreshes after grants and last-source removal', async () => {
  permissions.push('users.view', 'users.manage', 'clients.manage')
  api.listAppAssignments.mockResolvedValue({ data: assignments })
  api.listUsers2.mockResolvedValue({
    data: { items: [{ id: 'new', email: 'new@test' }], total: 1 },
  })
  api.listEmployeeGroups.mockResolvedValue({
    data: { items: [{ id: 'g', name: 'Sales', memberCount: 12 }], total: 1 },
  })
  api.createAppAssignments.mockResolvedValue({ data: assignments })
  api.deleteAppAssignment.mockResolvedValue({})
  renderWithProviders(<ClientAppAssignmentsTab {...props} name="Payroll" />)
  fireEvent.click(await screen.findByText('Add assignments'))
  fireEvent.click(await screen.findByLabelText('new@test'))
  fireEvent.click(await screen.findByLabelText(/Sales/))
  expect(props.dirty).toHaveBeenLastCalledWith(true)
  const grant = screen.getByText('Assign app (2)')
  fireEvent.click(grant)
  const review = screen.getByRole('alertdialog')
  expect(review).toHaveTextContent('Employees · new@test')
  expect(review).toHaveTextContent('Employee groups · Sales · Employees 12')
  fireEvent.click(screen.getByText('Cancel'))
  expect(api.createAppAssignments).not.toHaveBeenCalled()
  fireEvent.click(grant)
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() => expect(api.listAppAssignments).toHaveBeenCalledTimes(2))
  expect(api.createAppAssignments).toHaveBeenCalledWith({
    path: { clientAppId: 'app' },
    body: { userIds: ['new'], groupIds: ['g'] },
  })
  expect(props.dirty).toHaveBeenLastCalledWith(false)
  fireEvent.click(screen.getByText('Remove assignment'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Last source')
  expect(api.deleteAppAssignment).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() => expect(api.listAppAssignments).toHaveBeenCalledTimes(3))
  expect(api.deleteAppAssignment).toHaveBeenCalledWith({
    path: { clientAppId: 'app', assignmentId: 'direct' },
  })
})

for (const entry of ['application', 'employee']) {
  it.each([
    [false, false, false, 'Assignments control portal visibility.'],
    [true, false, false, 'Managed access ends immediately. SCIM is off.'],
    [true, true, false, 'Managed access ends immediately and downstream deactivation starts.'],
    [true, true, true, 'Other assignments remain. Access and downstream accounts are unchanged.'],
  ] as const)(
    entry + ' removal explains actual effects (managed=%s, SCIM=%s, other source=%s)',
    async (assignmentRequired, outboundScimEnabled, other, impact) => {
      permissions.push('users.view', 'users.manage', 'clients.manage')
      const policy = { assignmentRequired, outboundScimEnabled }
      const sources = [
        { assignmentId: 'direct' },
        ...(other ? [{ assignmentId: 'from-group', groupId: 'g', groupName: 'Sales' }] : []),
      ]
      api.listAppAssignments.mockResolvedValue({
        data: {
          ...assignments,
          ...policy,
          effectiveEmployees: [{ userId: 'u', email: 'assigned@test', sources }],
        },
      })
      api.listClientApps.mockResolvedValue({ data: { items: [], total: 0 } })
      api.listUserGroups.mockResolvedValue({ data: [] })
      api.getUserOffboardingSummary.mockResolvedValue({ data: { apps: [], userStatus: 'normal' } })
      api.listUserAppAssignments.mockResolvedValue({
        data: { apps: [{ ...policy, clientAppId: 'app', clientName: 'Payroll', sources }] },
      })
      renderWithProviders(
        entry === 'employee' ? (
          <UserIdentityCenterSections email="assigned@test" userId="u" />
        ) : (
          <ClientAppAssignmentsTab {...props} name="Payroll" />
        )
      )
      fireEvent.click(await screen.findByText('Remove assignment'))
      const dialog = screen.getByRole('alertdialog')
      expect(dialog).toHaveTextContent(impact)
      if (!assignmentRequired || other)
        expect(dialog).not.toHaveTextContent('access ends immediately')
      if (!outboundScimEnabled || other)
        expect(dialog).not.toHaveTextContent('downstream deactivation starts')
      fireEvent.click(screen.getByText('Cancel'))
      expect(api.deleteAppAssignment).not.toHaveBeenCalled()
    }
  )
}
