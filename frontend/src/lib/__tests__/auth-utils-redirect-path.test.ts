import { beforeEach, describe, expect, it } from 'vitest'
import { useAuthStore } from '@/stores/auth-store'
import { getRedirectPath } from '@/lib/auth-utils'

/**
 * WHY: the post-login redirect must route on what the target page actually
 * requires. The /{realm}/manage dashboard is gated on `dashboard.view`, so a
 * section-scoped admin (e.g. the billing-only paywall demo role) must land on
 * the first manage section they can open — sending them to '/manage' leaves
 * them on a stats panel that 403s, and '/user/profile' hides the console they
 * are entitled to use.
 */
describe('getRedirectPath (post-login redirect decision)', () => {
  beforeEach(() => {
    useAuthStore.getState().reset()
  })

  it('sends billing-only users to the first billing section, not the dashboard they cannot open', () => {
    useAuthStore.getState().setUserPermissions(['billing.view'], [])
    expect(getRedirectPath()).toBe('/manage/billing/payment-providers')
  })

  it('sends points-only users to the points wallets section', () => {
    useAuthStore.getState().setUserPermissions(['points.view'], [])
    expect(getRedirectPath()).toBe('/manage/points/wallets')
  })

  it('sends users with no manage-section permission to the user profile', () => {
    useAuthStore.getState().setUserPermissions([], [])
    expect(getRedirectPath()).toBe('/user/profile')
  })

  it('sends dashboard.view holders to the admin dashboard', () => {
    useAuthStore.getState().setUserPermissions(['dashboard.view'], [])
    expect(getRedirectPath()).toBe('/manage')
  })

  it('accepts the colon permission separator like the rest of the auth layer', () => {
    useAuthStore.getState().setUserPermissions(['dashboard:view'], [])
    expect(getRedirectPath()).toBe('/manage')

    useAuthStore.getState().setUserPermissions(['billing:view'], [])
    expect(getRedirectPath()).toBe('/manage/billing/payment-providers')
  })
})
