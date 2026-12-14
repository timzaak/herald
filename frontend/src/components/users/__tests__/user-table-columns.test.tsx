/**
 * Column-order and actions-aggregation contract for the users list table.
 *
 * WHY these assertions exist (product decisions for /manage/users):
 * - Roles sit DIRECTLY after Nickname — identity columns read as one block,
 *   not split by status/createdAt.
 * - The Actions column aggregates: the "Details" entry navigates to the user
 *   detail page; every row mutation (edit/reset/sessions/phone/delete) lives
 *   behind the ⋯ dropdown so the row stays scannable.
 *
 * `UserTable` consumes already-resolved rows (no internal query), so a plain
 * `render` suffices — no `QueryClientProvider` needed (same setup as
 * user-sessions-permission-gating.test.tsx).
 */

import { describe, it, expect, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { UserTable } from '../user-table'
import { makeUserResponse as makeRow } from '@/test/fixtures/user'

describe('UserTable — column order', () => {
  it('renders the Roles column directly after Nickname', () => {
    render(<UserTable data={[makeRow()]} />)

    // Relative order, not absolute positions: inserting a future column
    // before Nickname must not break the "roles follow nickname" contract.
    const headers = screen.getAllByRole('columnheader').map((h) => h.textContent)
    expect(headers.indexOf('Roles')).toBe(headers.indexOf('Nickname') + 1)
  })
})

describe('UserTable — actions aggregation', () => {
  it('renders the Details entry and forwards the row user to the parent', async () => {
    const onViewDetail = vi.fn()

    render(<UserTable data={[makeRow()]} onViewDetail={onViewDetail} />)

    await userEvent.setup().click(screen.getByTestId('user-table-0-detail-button'))

    // The row user (not just the id) is forwarded — the route builds the
    // detail navigation from it.
    expect(onViewDetail).toHaveBeenCalledTimes(1)
    expect(onViewDetail).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'u-1', email: 'alice@example.com' })
    )
  })

  it('keeps row mutations behind the ⋯ dropdown, not inline', async () => {
    render(<UserTable data={[makeRow()]} onEdit={vi.fn()} onDelete={vi.fn()} />)

    // Before opening the menu, the inline surface holds only the Details
    // entry and the trigger — the aggregation the redesign is about.
    expect(screen.queryByTestId('user-table-0-edit-button')).not.toBeInTheDocument()
    expect(screen.queryByTestId('user-table-0-delete-button')).not.toBeInTheDocument()

    await userEvent.setup().click(screen.getByTestId('user-table-0-actions-menu'))

    // The portaled menu exposes the mutations (menu items only exist once
    // the trigger is clicked — Radix mounts content on open).
    expect(await screen.findByTestId('user-table-0-edit-button')).toBeInTheDocument()
    expect(screen.getByTestId('user-table-0-delete-button')).toBeInTheDocument()
  })
})
