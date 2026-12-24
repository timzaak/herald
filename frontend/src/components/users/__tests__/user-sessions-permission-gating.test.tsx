// Component half of the sessions gating contract: the Sessions menu item renders
// only when the parent passes onManageSessions (the route passes it only for users.manage).
import { describe, it, expect, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { UserTable } from '../user-table'
import { makeUserResponse as makeRow } from '@/test/fixtures/user'

describe('UserTable sessions entry — permission gating via onManageSessions', () => {
  describe('manager (onManageSessions provided)', () => {
    it('renders the Sessions menu item and invokes the handler with the row user', async () => {
      const user = userEvent.setup()
      const onManageSessions = vi.fn()

      render(<UserTable data={[makeRow()]} onManageSessions={onManageSessions} />)

      await user.click(screen.getByTestId('user-table-0-actions-menu'))

      const sessionsButton = await screen.findByTestId('user-table-0-sessions-button')
      expect(sessionsButton).toBeInTheDocument()

      // The row user object is forwarded, not just fired.
      await user.click(sessionsButton)
      expect(onManageSessions).toHaveBeenCalledTimes(1)
      expect(onManageSessions).toHaveBeenCalledWith(
        expect.objectContaining({ id: 'u-1', email: 'alice@example.com' })
      )
    })
  })

  describe('view-only (onManageSessions omitted)', () => {
    it('does not render the Sessions menu item', async () => {
      // Omitting onManageSessions expresses "no users.manage"; the entry must be
      // absent entirely, not disabled.
      const user = userEvent.setup()

      // Other menu actions still render — the gap must be the sessions item specifically.
      render(<UserTable data={[makeRow()]} onEdit={vi.fn()} onDelete={vi.fn()} />)

      await user.click(screen.getByTestId('user-table-0-actions-menu'))
      await screen.findByTestId('user-table-0-edit-button')

      expect(screen.queryByTestId('user-table-0-sessions-button')).not.toBeInTheDocument()
    })
  })
})
