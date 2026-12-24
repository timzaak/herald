import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { useEffect, useRef } from 'react'
import { toast } from 'sonner'
import { completeFirstPartyPkceCallback } from '@/lib/auth-utils'
import { realmPath, resolvedRealmFromPath } from '@/lib/realm-routing'
import { useAuthStore } from '@/stores/auth-store'
import { m } from '@/paraglide/messages'

/**
 * FirstParty OAuth callback route: the provider answers the top-level nav
 * with a 302 to `/callback?code=...&state=...` (social login seeded a
 * downstream PKCE transaction first). Completes the exchange and routes to
 * the landing page; denial or failed/expired exchange bounces back to login.
 */
export function FirstPartyCallbackPage() {
  const router = useNavigate()
  // Strict-mode / double-mount guard: the PKCE code is single-use, so the
  // completion effect must never fire twice.
  const started = useRef(false)

  useEffect(() => {
    if (started.current) return
    started.current = true
    const url = new URL(window.location.href)
    const isCustomDomain = resolvedRealmFromPath(url.pathname).isCustomDomain
    const loginHref = (realmId: string | undefined) => {
      if (isCustomDomain) return '/auth/login'
      return realmId ? `/${realmId}/auth/login` : '/'
    }
    const pkceRealm = useAuthStore.getState().getPkceState()?.realmId

    if (url.searchParams.has('error')) {
      // Provider denial/failure: the backend already consumed the downstream
      // state, so the local PKCE transaction is dead — clear it now or the
      // next attempt reuses the spent state and keeps failing until TTL.
      useAuthStore.getState().setPkceState(null)
      toast.error(m['auth.login.oauth_callback_error']())
      void router({ href: loginHref(pkceRealm), replace: true })
      return
    }

    completeFirstPartyPkceCallback()
      .then((redirectPath) => {
        const href = pkceRealm
          ? realmPath({ realmId: pkceRealm, isCustomDomain }, redirectPath)
          : redirectPath
        void router({ href, replace: true })
      })
      .catch(() => {
        // tryCompletePkceExchange already reset the session/store state.
        toast.error(m['auth.login.oauth_callback_error']())
        void router({ href: loginHref(pkceRealm), replace: true })
      })
  }, [router])

  return (
    <div
      className="flex min-h-screen items-center justify-center text-sm text-muted-foreground"
      data-testid="first-party-callback-pending"
    >
      {m['auth.login.oauth_callback_pending']()}
    </div>
  )
}

export const Route = createFileRoute('/callback')({
  component: FirstPartyCallbackPage,
})
