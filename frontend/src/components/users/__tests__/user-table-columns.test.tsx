// Column-order contract: Roles sit directly after Nickname; row mutations live behind the ⋯ dropdown.

import { describe, it, expect, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { UserTable } from '../user-table'
import { makeUserResponse as makeRow } from '@/test/fixtures/user'

describe('UserTable — column order', () => {
  it('renders the Roles column directly after Nickname', () => {
    render(<UserTable data={[makeRow()]} />)

    // Relative order, not absolute positions: a future column before Nickname must not break this.
    const headers = screen.getAllByRole('columnheader').map((h) => h.textContent)
    expect(headers.indexOf('Roles')).toBe(headers.indexOf('Nickname') + 1)
  })
})

describe('UserTable — actions aggregation', () => {
  it('renders the Details entry and forwards the row user to the parent', async () => {
    const onViewDetail = vi.fn()

    render(<UserTable data={[makeRow()]} onViewDetail={onViewDetail} />)

    await userEvent.setup().click(screen.getByTestId('user-table-0-detail-button'))

    expect(onViewDetail).toHaveBeenCalledTimes(1)
    expect(onViewDetail).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'u-1', email: 'alice@example.com' })
    )
  })

  it('keeps row mutations behind the ⋯ dropdown, not inline', async () => {
    render(<UserTable data={[makeRow()]} onEdit={vi.fn()} onDelete={vi.fn()} />)

    expect(screen.queryByTestId('user-table-0-edit-button')).not.toBeInTheDocument()
    expect(screen.queryByTestId('user-table-0-delete-button')).not.toBeInTheDocument()

    await userEvent.setup().click(screen.getByTestId('user-table-0-actions-menu'))

    expect(await screen.findByTestId('user-table-0-edit-button')).toBeInTheDocument()
    expect(screen.getByTestId('user-table-0-delete-button')).toBeInTheDocument()
  })
})
