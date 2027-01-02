import { vi, it, expect, beforeEach } from 'vitest'
import { screen, fireEvent, waitFor } from '@testing-library/react'
import { renderWithProviders } from '@/test/utils/render'
import { SamlIdpTab } from '../saml-idp-tab'
const api = vi.hoisted(() => ({
  getRealmSamlIdpConfig: vi.fn(),
  generateStandbySamlIdpCert: vi.fn(),
  activateStandbySamlIdpCert: vi.fn(),
  retireSamlIdpCert: vi.fn(),
}))
vi.mock('@/lib/api-generated', () => api)
vi.mock('@/lib/realm-routing', () => ({ useResolvedRealmId: () => 'acme' }))
const active = { id: 'old', fingerprintSha256: 'AAA' }
const standby = { id: 'next', fingerprintSha256: 'BBB' }
const initial = {
  rotationStage: 'single_active',
  activeCertificate: active,
  affectedSpApps: [{ clientAppId: 'a', clientName: 'Payroll', spEntityId: 'urn:payroll' }],
}
beforeEach(() => {
  vi.clearAllMocks()
  api.getRealmSamlIdpConfig.mockResolvedValue({ data: initial })
})
it('does not expose rotation to viewers', async () => {
  renderWithProviders(<SamlIdpTab canManage={false} />)
  expect(await screen.findByText(/AAA/)).toBeVisible()
  expect(screen.queryByText('Generate standby certificate')).toBeNull()
})
it('publishes, switches after impact review and retires only the previous certificate', async () => {
  let data: Record<string, unknown> = initial
  api.getRealmSamlIdpConfig.mockImplementation(async () => ({ data }))
  api.generateStandbySamlIdpCert.mockImplementation(async () => ({
    data: (data = { ...initial, rotationStage: 'standby_published', standbyCertificate: standby }),
  }))
  api.activateStandbySamlIdpCert.mockImplementation(async () => ({
    data: (data = {
      ...initial,
      rotationStage: 'switched_previous_retained',
      previousCertificate: active,
      activeCertificate: standby,
    }),
  }))
  api.retireSamlIdpCert.mockImplementation(async () => ({
    data: (data = { ...initial, activeCertificate: standby }),
  }))
  renderWithProviders(<SamlIdpTab canManage />)
  fireEvent.click(await screen.findByText('Generate standby certificate'))
  fireEvent.click(screen.getByText('Confirm'))
  fireEvent.click(await screen.findByText('Switch to standby certificate'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('Payroll')
  expect(api.activateStandbySamlIdpCert).not.toHaveBeenCalled()
  fireEvent.click(screen.getByText('Confirm'))
  await screen.findByText('Previous signer')
  fireEvent.click(screen.getByText('Remove certificate'))
  expect(screen.getByRole('alertdialog')).toHaveTextContent('AAA')
  fireEvent.click(screen.getByText('Confirm'))
  await waitFor(() =>
    expect(api.retireSamlIdpCert).toHaveBeenCalledWith({
      path: { certId: 'old' },
      body: { confirmed: true },
    })
  )
  expect(await screen.findByText('Generate standby certificate')).toBeVisible()
})
