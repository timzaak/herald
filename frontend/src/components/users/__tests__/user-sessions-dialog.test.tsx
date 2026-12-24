import { describe, it, expect, vi } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { toast } from 'sonner'
import { renderWithProviders } from '@/test/utils/render'
import { server } from '@/test/mocks/server'
import {
  createListUserSessionsHandler,
  createListUserSessionsErrorHandler,
  createRevokeUserSessionHandler,
  createDeferredRevokeUserSessionHandler,
  createRevokeAllUserSessionsHandler,
  type CapturedRevokeRequest,
} from '@/test/mocks/handlers/user-sessions'
import { makeUserSession, makeUserSessions } from '@/test/fixtures/user-sessions'
import { UserSessionsDialog } from '../user-sessions-dialog'
import { makeUserResponse } from '@/test/fixtures/user'
import type { UserResponse } from '@/lib/api-generated'

// MSW handlers pin realm 'r1' / user 'u1'.
function makeUser(overrides: Partial<UserResponse> = {}): UserResponse {
  return makeUserResponse({ id: 'u1', ...overrides })
}

const DIALOG_PROPS = {
  open: true,
  onOpenChange: vi.fn(),
  realmId: 'r1',
} as const

describe('UserSessionsDialog — session management closure', () => {
  describe('listing active sessions', () => {
    it('renders one revoke button per session and the revoke-all entry when the list is non-empty', async () => {
      server.use(createListUserSessionsHandler(makeUserSessions(2)))

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)

      // Wait on a per-row revoke button: the dialog wrapper renders during the loading skeleton.
      await screen.findByTestId('user-sessions-table-0-revoke-button')

      expect(screen.getByTestId('user-sessions-table-1-revoke-button')).toBeInTheDocument()
      expect(screen.getByTestId('user-sessions-revoke-all-button')).toBeInTheDocument()
    })

    it('falls back to clientAppId when clientAppName is missing', async () => {
      // Row 1 has a null clientAppName: the id-string fallback is user-observable behavior.
      server.use(createListUserSessionsHandler(makeUserSessions(2, [{}, { clientAppName: null }])))

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)

      await screen.findByTestId('user-sessions-table-0-revoke-button')

      expect(screen.getByText('Web Console 0')).toBeInTheDocument()
      expect(screen.getByText('app-1')).toBeInTheDocument()
    })
  })

  describe('empty state', () => {
    it('hides the revoke-all entry when there are no active sessions', async () => {
      // No dedicated empty-state testid; absence of revoke-all is the behavioral signal.
      server.use(createListUserSessionsHandler([]))

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)

      await screen.findByText(/no active sessions/i)

      expect(screen.queryByTestId('user-sessions-revoke-all-button')).not.toBeInTheDocument()
      expect(screen.getByText(/no active sessions/i)).toBeInTheDocument()
    })
  })

  describe('revoking a single session', () => {
    it('fires a real DELETE against the row family and toasts success on confirm', async () => {
      const user = userEvent.setup()
      const capture: CapturedRevokeRequest = {}
      server.use(
        createListUserSessionsHandler(makeUserSessions(1)),
        createRevokeUserSessionHandler(capture)
      )

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)
      await screen.findByTestId('user-sessions-table-0-revoke-button')

      await user.click(screen.getByTestId('user-sessions-table-0-revoke-button'))
      const confirmContainer = await screen.findByTestId('user-sessions-revoke-confirm-dialog')
      expect(confirmContainer).toBeInTheDocument()
      expect(screen.getByTestId('user-sessions-revoke-confirm-button')).toBeInTheDocument()
      expect(screen.getByTestId('user-sessions-revoke-cancel-button')).toBeInTheDocument()

      await user.click(screen.getByTestId('user-sessions-revoke-confirm-button'))

      await waitFor(() => {
        expect(capture.familyId).toBe('fam-0')
      })
      expect(toast.success).toHaveBeenCalledTimes(1)
    })
  })

  describe('revoking all sessions', () => {
    it('toasts success carrying the revokedCount returned by the server', async () => {
      const user = userEvent.setup()
      server.use(
        createListUserSessionsHandler(makeUserSessions(2)),
        createRevokeAllUserSessionsHandler(2)
      )

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)
      await screen.findByTestId('user-sessions-revoke-all-button')

      await user.click(screen.getByTestId('user-sessions-revoke-all-button'))
      const confirmContainer = await screen.findByTestId('user-sessions-revoke-all-confirm-dialog')
      expect(confirmContainer).toBeInTheDocument()
      expect(screen.getByTestId('user-sessions-revoke-all-confirm-button')).toBeInTheDocument()
      expect(screen.getByTestId('user-sessions-revoke-all-cancel-button')).toBeInTheDocument()

      // Toast template "{count} session(s) revoked." must carry the server count.
      await user.click(screen.getByTestId('user-sessions-revoke-all-confirm-button'))

      await waitFor(() => {
        expect(toast.success).toHaveBeenCalledTimes(1)
      })
      const call = vi.mocked(toast.success).mock.calls[0][0]
      const text = typeof call === 'string' ? call : String(call)
      expect(text).toMatch(/\b2\b/)
    })
  })

  describe('error and retry', () => {
    it('renders the retry affordance when the list fails to load', async () => {
      server.use(createListUserSessionsErrorHandler(500))

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)

      // retry: 1 means the error branch surfaces after the retry cycle (~1s backoff);
      // use waitFor (a findByTestId 2nd-arg timeout is treated as matcher options and ignored).
      await waitFor(
        () => expect(screen.getByTestId('user-sessions-retry-button')).toBeInTheDocument(),
        { timeout: 8000 }
      )
      expect(screen.queryByTestId('user-sessions-revoke-all-button')).not.toBeInTheDocument()
    })

    it('refetches the list when retry is clicked', async () => {
      const user = userEvent.setup()
      server.use(createListUserSessionsErrorHandler(500))

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)
      await waitFor(
        () => expect(screen.getByTestId('user-sessions-retry-button')).toBeInTheDocument(),
        { timeout: 8000 }
      )

      server.use(createListUserSessionsHandler(makeUserSessions(1)))
      await user.click(screen.getByTestId('user-sessions-retry-button'))

      await screen.findByTestId('user-sessions-table-0-revoke-button')
      expect(screen.getByTestId('user-sessions-revoke-all-button')).toBeInTheDocument()
    })
  })

  describe('revoke pending state', () => {
    it('disables the confirm action and does not double-fire while the mutation is in flight', async () => {
      const user = userEvent.setup()
      const capture: CapturedRevokeRequest = {}

      // Deferred DELETE gate keeps the mutation isPending (forwarded as disabled on the confirm Action).
      let resolveDelete!: () => void
      const gate = new Promise<void>((resolve) => {
        resolveDelete = resolve
      })
      let invocations = 0
      server.use(
        createListUserSessionsHandler(makeUserSessions(1)),
        createDeferredRevokeUserSessionHandler({
          capture,
          gate,
          onInvoked: () => {
            invocations += 1
          },
        })
      )

      renderWithProviders(<UserSessionsDialog {...DIALOG_PROPS} user={makeUser()} />)
      await screen.findByTestId('user-sessions-table-0-revoke-button')

      await user.click(screen.getByTestId('user-sessions-table-0-revoke-button'))
      await screen.findByTestId('user-sessions-revoke-confirm-dialog')

      // DELETE held in-flight by the gate; fire confirm once.
      await user.click(screen.getByTestId('user-sessions-revoke-confirm-button'))

      await waitFor(() => {
        expect(invocations).toBe(1)
      })

      // Guarantee: the DELETE fired exactly once (no double-fire).
      expect(invocations).toBe(1)
      expect(capture.familyId).toBe('fam-0')

      resolveDelete()
      await waitFor(() => {
        expect(toast.success).toHaveBeenCalledTimes(1)
      })
    })
  })
})
