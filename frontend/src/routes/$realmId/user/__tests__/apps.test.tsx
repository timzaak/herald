import { it, expect, vi } from 'vitest'
import { screen, fireEvent } from '@testing-library/react'
import { renderWithProviders } from '@/test/utils/render'
import { UserPortalAppsPage } from '@/components/profile/user-portal-apps-page'
const list = vi.hoisted(() => vi.fn())
vi.mock('@/lib/api-generated', () => ({ listPortalApps: list }))
vi.mock('@/lib/realm-routing', () => ({ useResolvedRealmId: () => 'acme' }))
it('distinguishes a failed load from an empty portal and only links ready apps with safe URLs', async () => {
  list
    .mockResolvedValueOnce({ error: { message: 'offline' } })
    .mockResolvedValueOnce({ data: { apps: [] } })
    .mockResolvedValue({
      data: {
        apps: ['ready', 'provisioning', 'blocked', 'ready'].map((accessStatus, id) => ({
          id,
          name: 'App ' + id,
          accessStatus,
          loginUrl: id === 3 ? 'javascript:alert(1)' : 'https://app.test/' + id,
        })),
      },
    })
  renderWithProviders(<UserPortalAppsPage />)
  expect(screen.getByRole('status')).toBeVisible()
  expect(await screen.findByRole('alert')).toBeVisible()
  expect(screen.queryByText(/No apps/)).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /retry/i }))
  expect(await screen.findByText(/No apps/)).toBeVisible()
  fireEvent.click(screen.getByText('Refresh status'))
  expect(await screen.findByText(/Account setup/)).toBeVisible()
  expect(screen.getByText(/Access blocked/)).toBeVisible()
  expect(screen.getAllByRole('link')).toHaveLength(1)
  expect(screen.getByRole('link')).toHaveAttribute('href', 'https://app.test/0')
})
