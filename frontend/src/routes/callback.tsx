import { createFileRoute, useNavigate } from '@tanstack/react-router'
import { useEffect, useRef } from 'react'
import { toast } from 'sonner'
import { completeFirstPartyPkceCallback } from '@/lib/auth-utils'
import { realmPath, resolvedRealmFromPath } from '@/lib/realm-routing'
import { useAuthStore } from '@/stores/auth-store'
import { m } from '@/paraglide/messages'

/**
 * FirstParty OAuth callback landing route (`FIRST_PARTY_CALLBACK_PATH`). The
 * social-login buttons seed a downstream PKCE transaction before redirecting
 * to the provider, so the provider callback answers the top-level navigation
 * with a 302 to `/callback?code=...&state=...` instead of a JSON session
 * body. This route completes the exchange in the browser and routes to the
 * authenticated landing page; a provider denial (`?error=...`) or a failed /
 * expired exchange bounces back to the login page of the originating realm.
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
      // The user denied the authorization (or the provider failed); the
      // backend already consumed the pending downstream state, so the local
      // PKCE transaction is dead too. Clear it now or the next social-login
      // attempt would reuse the spent state and keep failing until the TTL
      // lapses.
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
