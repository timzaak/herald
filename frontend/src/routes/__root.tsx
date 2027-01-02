import { matchesFreshLogin } from '@/lib/saml-fresh-login'
import {
  createRootRouteWithContext,
  Outlet,
  redirect,
  isRedirect,
  useRouter,
} from '@tanstack/react-router'
import { Toaster } from '@/components/ui/sonner'
import { useQuery, useMutation, useQueryClient, type QueryClient } from '@tanstack/react-query'
import {
  initializeAuth,
  checkAdminPermission,
  getRedirectPath,
  hasDashboardViewPermission,
  logoutFlow,
} from '@/lib/auth-utils'
import {
  ADMIN_WEB_CONSOLE_CLIENT_ID,
  USER_ACCOUNT_CENTER_CLIENT_ID,
} from '@/lib/constants/auth-constants'
import { useAuthStore, useIsAuthenticated } from '@/stores/auth-store'
import type { FirstPartyClientId } from '@/lib/constants/auth-constants'
import {
  ClientSwitchHydrationError,
  completeFirstPartyClientSwitchWithReauth,
  resolveReauthTicketError,
} from '@/lib/auth-utils'
import { SsoReauthDialog } from '@/components/auth/sso-reauth-panel'
import { ReconsentDialog } from '@/components/legal/ReconsentDialog'
import { RootRouteError } from '@/components/route-error'
import {
  consentStatusQueryOptions,
  recordConsentMutation,
  toRecordConsentRequestFromStatus,
  queryKeys,
} from '@/data/query-options'
import { lazy, Suspense, useState } from 'react'
import {
  realmPath,
  resolveRealmContext,
  resolvedRealmFromPath,
  classifyRealmRoute,
  isCustomDomainPath,
  isFirstPartyCallbackPath,
  isRealmScopedPublicPath,
  realmRelativePath,
} from '@/lib/realm-routing'
import { realmSessionChangedError } from '@/lib/herald-client'
import { isPlaceholderEmail } from '@/lib/placeholder-email'
import { m } from '@/paraglide/messages'

const Devtools = import.meta.env.DEV
  ? lazy(() => import('@/components/devtools').then((m) => ({ default: m.Devtools })))
  : () => null

type RouterContext = {
  queryClient: QueryClient
}

const queryScopes = new WeakMap<QueryClient, string>()

export const Route = createRootRouteWithContext<RouterContext>()({
  // Establish realm and authentication before any child guard or loader runs.
  beforeLoad: async ({ location, context, abortController }) => {
    const pathname = location.pathname
    const checkNavigation = () => {
      if (abortController?.signal.aborted)
        throw new DOMException('Navigation changed', 'AbortError')
    }

    const realmContext = await resolveRealmContext(pathname)
    checkNavigation()
    if (isFirstPartyCallbackPath(pathname)) {
      return { realmContext }
    }
    const { realmId } = realmContext

    if (realmContext.isCustomDomain && !isCustomDomainPath(pathname)) {
      const relativePath = realmRelativePath(realmContext, pathname)
      if (relativePath === pathname) throw new Error('URL realm does not match the custom domain')
      throw redirect({
        to: relativePath,
        search: location.search,
        hash: location.hash || true,
        replace: true,
      })
    }
    // Canonicalize the legacy public entrances on the main domain.
    if (!realmContext.isCustomDomain && isRealmScopedPublicPath(pathname)) {
      throw redirect({
        to: realmPath(realmContext, pathname),
        search: location.search,
        hash: location.hash || true,
        replace: true,
      })
    }

    if (useAuthStore.getState().realmId !== realmId) {
      // Stop the previous realm's in-flight queries; the cache-clear scope
      // check below fires whenever this does.
      await context.queryClient.cancelQueries()
      checkNavigation()
    }

    const { isRootPath, routePath, isRealmRootPath, isAuthRoute, isLegalRoute, isManageRoute } =
      classifyRealmRoute(realmContext, pathname)
    const loginParams = new URLSearchParams(location.searchStr)
    const isOrgLogin =
      routePath === '/auth/login' &&
      [
        'orgId',
        'org_id',
        'orgChallenge',
        'org_challenge',
        'enterpriseError',
        'enterprise_error',
      ].some((key) => loginParams.get(key))
    // A failed consent-ticket handoff forwards the visitor to /auth/login for
    // a fresh login (consent continues as the freshly logged-in account, not
    // the restored session). Without this exemption the authenticated-bounce
    // below would drop the OAuth continuation params and the flow could
    // never finish.
    const isConsentTicketFailedLogin =
      routePath === '/auth/login' && loginParams.get('consentTicketFailed') === '1'
    // The OAuth consent page is an /auth route that REQUIRES an authenticated
    // user; exempt it from the authenticated-bounce or the continuation params
    // are dropped and the authorization can never finish (it forwards anonymous
    // users to /auth/login itself).
    const freshLogin = matchesFreshLogin(realmId, routePath, loginParams.get('redirect'))
    const isOAuthConsentRoute =
      routePath.startsWith('/auth/consent') || routePath === '/auth/saml-continue'

    try {
      const targetClientId =
        isAuthRoute || isLegalRoute
          ? null
          : isManageRoute
            ? ADMIN_WEB_CONSOLE_CLIENT_ID
            : USER_ACCOUNT_CENTER_CLIENT_ID
      const result = await initializeAuth(realmId, targetClientId)
      checkNavigation()
      // A session minted for another realm cannot serve this realm's pages
      // (Bearer 403s on realm-scoped endpoints) — for routing it is no session:
      // without this, the bounce would exile a cross-realm user from /auth/login
      // and a third-party authorize could never complete.
      const sessionMatchesRealm = useAuthStore.getState().realmId === realmId
      const authenticated = result.authenticated && sessionMatchesRealm
      // A QueryClient belongs to one authenticated identity at a time. This
      // covers legacy static user-query keys as well as realm-scoped queries.
      const session = useAuthStore.getState()
      const scope = JSON.stringify([
        realmId,
        authenticated,
        session.user?.id,
        result.clientId,
        // The fingerprint tracks the permission SET — the backend's order is
        // not contractual, and an order-only change must not flush the cache.
        [...session.permissions].sort(),
        [...session.roles].sort(),
      ])
      if (queryScopes.get(context.queryClient) !== scope) {
        await context.queryClient.cancelQueries()
        checkNavigation()
        if (useAuthStore.getState().realmId !== session.realmId) throw realmSessionChangedError()
        context.queryClient.clear()
        queryScopes.set(context.queryClient, scope)
      }

      // SSO re-auth interception (US-SP-008): 403 `reauth_required` leaves the
      // source session intact. Fall back to the source home BEFORE the target
      // loaders run (they would 403 with the source token); the dialog follows.
      if (authenticated && result.reauthRequiredForClientId) {
        useAuthStore.getState().setPendingSsoReauth({
          realmId,
          targetClientId: result.reauthRequiredForClientId,
          targetPath: `${pathname}${location.searchStr ?? ''}${location.hash ? `#${location.hash}` : ''}`,
        })
        throw redirect({
          to: realmPath(
            realmContext,
            result.clientId === ADMIN_WEB_CONSOLE_CLIENT_ID ? '/manage' : '/user/profile'
          ),
          replace: true,
        })
      }

      // Placeholder-email completion gate (non-skippable): placeholder-mailbox
      // accounts must bind a real address before any business page loads.
      // Exempted: bind/confirm pages and public auth/legal surfaces. Gating is
      // first-party only — downstream authorization flows are untouched.
      if (
        authenticated &&
        session.user &&
        isPlaceholderEmail(session.user.email) &&
        !isAuthRoute &&
        !isLegalRoute &&
        routePath !== '/user/bind-email' &&
        !routePath.startsWith('/user/change-email/confirm')
      ) {
        throw redirect({
          to: realmPath(realmContext, '/user/bind-email'),
          replace: true,
        })
      }

      if (isRootPath) {
        if (!authenticated) {
          throw redirect({
            to: realmPath(realmContext, '/auth/login'),
            search: { redirect: '/' },
          })
        }

        throw redirect({
          to: realmPath(realmContext, '/user/profile'),
        })
      }

      // Realm root is the personal product entry point.
      if (isRealmRootPath && authenticated) {
        throw redirect({
          to: realmPath(realmContext, '/user/profile'),
        })
      }

      // Auth routes redirect authenticated users away, except legal pages,
      // the OAuth consent page (authenticated-only), fresh logins after a
      // failed consent-ticket handoff, and cross-realm sessions (a user must
      // reach this realm's login to re-authenticate).
      if (
        isAuthRoute &&
        authenticated &&
        sessionMatchesRealm &&
        !isOAuthConsentRoute &&
        !freshLogin &&
        !isOrgLogin &&
        !isConsentTicketFailedLogin
      ) {
        // Same landing decision as the post-login redirect (getRedirectPath).
        throw redirect({
          to: realmPath(realmContext, getRedirectPath()),
        })
      }

      if (!isAuthRoute && !isLegalRoute && !authenticated) {
        const relativePath = routePath || '/'
        throw redirect({
          to: realmPath(realmContext, '/auth/login'),
          search: { redirect: relativePath },
        })
      }

      if (
        isManageRoute &&
        (result.clientId !== ADMIN_WEB_CONSOLE_CLIENT_ID || !checkAdminPermission())
      ) {
        throw redirect({
          to: realmPath(realmContext, '/user/profile'),
        })
      }

      // The dashboard index additionally requires `dashboard.view`: a
      // section-scoped admin would otherwise land on a dashboard whose stats
      // API 403s — forward them to the first console section they can open.
      if (/^\/manage\/?$/.test(routePath) && !hasDashboardViewPermission()) {
        throw redirect({
          to: realmPath(realmContext, getRedirectPath()),
        })
      }

      return { realmContext }
    } catch (error) {
      if (isRedirect(error)) {
        throw error
      }
      if (error instanceof DOMException && error.name === 'AbortError') throw error

      if (!isAuthRoute && !isLegalRoute) {
        const relativePath = routePath || '/'
        throw redirect({
          to: realmPath(realmContext, '/auth/login'),
          search: { redirect: relativePath },
        })
      }

      // Auth routes render and handle their own errors.
      return { realmContext }
    }
  },

  component: RootComponent,
  errorComponent: RootRouteError,
})

function RootComponent() {
  const router = useRouter()
  const queryClient = useQueryClient()
  const isAuthenticated = useIsAuthenticated()
  const pathname = router.state.location.pathname

  const realmContext = resolvedRealmFromPath(pathname)
  const realmId = realmContext.realmId

  const { isRootPath, isRealmRootPath, isAuthRoute, isLegalRoute } = classifyRealmRoute(
    realmContext,
    pathname
  )

  const isCoreRoute =
    isAuthenticated &&
    !isAuthRoute &&
    !isLegalRoute &&
    !isRootPath &&
    !isRealmRootPath &&
    !isFirstPartyCallbackPath(pathname)

  const { data: consentStatus } = useQuery({
    ...consentStatusQueryOptions(realmId),
    enabled: isCoreRoute,
  })

  const pendingItems = consentStatus?.items?.filter((item) => item.needs_reconsent) ?? []
  const needsReconsent = isCoreRoute && pendingItems.length > 0

  const consentMutation = useMutation({
    mutationFn: async () => {
      await recordConsentMutation(realmId, toRecordConsentRequestFromStatus(pendingItems))
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.consentStatus(realmId) })
    },
  })

  // SSO re-auth dialog (US-SP-008): completing the switch navigates to the
  // originally requested path (queryScopes flushes the cache on the clientId
  // change); cancelling keeps the source session untouched.
  const pendingSsoReauth = useAuthStore((s) => s.pendingSsoReauth)
  const [reauthAttempt, setReauthAttempt] = useState(0)
  const [reauthError, setReauthError] = useState<string | null>(null)
  const [switching, setSwitching] = useState(false)
  const ssoReauthActive = pendingSsoReauth !== null && pendingSsoReauth.realmId === realmId

  const handleSsoReauthVerified = async (reauthToken: string) => {
    if (!pendingSsoReauth || pendingSsoReauth.realmId !== realmId) return
    setSwitching(true)
    setReauthError(null)
    try {
      await completeFirstPartyClientSwitchWithReauth(
        realmId,
        pendingSsoReauth.targetClientId as FirstPartyClientId,
        reauthToken
      )
      const targetPath = pendingSsoReauth.targetPath
      useAuthStore.getState().setPendingSsoReauth(null)
      setSwitching(false)
      await router.navigate({ href: targetPath })
    } catch (err) {
      setSwitching(false)
      if (err instanceof ClientSwitchHydrationError) {
        useAuthStore.getState().setPendingSsoReauth(null)
        await router.navigate({ href: pendingSsoReauth.targetPath })
        return
      }
      setReauthError(resolveReauthTicketError(err) ?? m['reauth.failed']())
      setReauthAttempt((n) => n + 1)
    }
  }

  return (
    <>
      <div className="min-h-screen bg-background font-sans">
        <Outlet />
      </div>
      <Toaster />
      <Suspense>
        <Devtools />
      </Suspense>
      {needsReconsent && (
        <ReconsentDialog
          realmId={realmId}
          open={true}
          items={pendingItems}
          isPending={consentMutation.isPending}
          onAgree={() => consentMutation.mutate()}
          onLogout={() => logoutFlow(realmId)}
        />
      )}
      {ssoReauthActive && (
        <SsoReauthDialog
          open={true}
          targetTitle={m['reauth.sso_title']()}
          targetDescription={m['reauth.sso_switch_description']()}
          onVerified={(reauthToken) => void handleSsoReauthVerified(reauthToken)}
          onCancel={() => {
            useAuthStore.getState().setPendingSsoReauth(null)
            setReauthError(null)
          }}
          externalError={reauthError}
          isPending={switching}
          key={reauthAttempt}
        />
      )}
    </>
  )
}
