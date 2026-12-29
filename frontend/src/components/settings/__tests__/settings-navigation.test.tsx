import { useState, type ReactNode } from 'react'
import { render, screen } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { TabsContent } from '@/components/ui/tabs'
import { SettingsNavigation } from '../settings-navigation'

function TestSettings({ isAdminRealm, children }: { isAdminRealm: boolean; children: ReactNode }) {
  const [active, onChange] = useState('general')
  return (
    <SettingsNavigation active={active} onChange={onChange} isAdminRealm={isAdminRealm}>
      {children}
    </SettingsNavigation>
  )
}

describe('Settings navigation', () => {
  it('keeps edits visible while searching and restores the menu after selecting a match', async () => {
    const user = userEvent.setup()
    render(
      <TestSettings isAdminRealm={false}>
        <TabsContent value="general">
          <input aria-label="draft" />
        </TabsContent>
        <TabsContent value="email">SMTP settings</TabsContent>
      </TestSettings>
    )
    await user.type(screen.getByLabelText('draft'), 'name')
    const search = screen.getByRole('searchbox')
    await user.type(search, 'missing-setting')
    expect(screen.getByRole('status')).toBeVisible()
    await user.keyboard('{Escape}')
    expect(screen.getByLabelText('draft')).toHaveValue('name')
    await user.type(search, 'smtp')
    expect(screen.getAllByRole('tab')).toHaveLength(1)
    await user.click(screen.getByTestId('email-tab'))
    expect(screen.getByText('SMTP settings')).toBeVisible()
    expect(search).toHaveValue('')
    expect(screen.getByTestId('general-tab')).toBeVisible()
    expect(screen.queryByTestId('platform-signup-tab')).toBeNull()
  })

  it('allows admins to reach platform settings without activating panels on arrow navigation', async () => {
    const user = userEvent.setup()
    render(
      <TestSettings isAdminRealm>
        <TabsContent value="general">Details</TabsContent>
      </TestSettings>
    )
    screen.getByTestId('general-tab').focus()
    await user.keyboard('{ArrowDown}')
    expect(screen.getByTestId('white-label-tab')).toHaveFocus()
    expect(screen.getByText('Details')).toBeVisible()
    await user.click(screen.getByTestId('platform-signup-tab'))
    expect(screen.getByTestId('platform-signup-tab')).toHaveAttribute('aria-selected', 'true')
  })
})
