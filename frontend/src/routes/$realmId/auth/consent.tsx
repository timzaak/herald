import { createFileRoute, useRouter } from '@tanstack/react-router'
import { useMutation, useQuery } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import {
  oauthConsentDecision,
  oauthConsentProbe,
  oauthConsentTicketExchange,
  recordConsent,
} from '@/lib/api-generated'
import type { LegalAgreementSummary } from '@/lib/api-generated'
import { consentSearchSchema, type ConsentSearchParams } from '@/lib/schemas/search-params'
import { getErrorMessage } from '@/lib/error-utils'
import {
  completeLoginAfterOneTap,
  resolveReauthTicketError,
  validateOAuthParams,
} from '@/lib/auth-utils'
import { useIsAuthenticated, useRealmId } from '@/stores/auth-store'
import { AuthPageWrapper } from '@/components/auth/auth-page-wrapper'
import { AuthorizeConfirm } from '@/components/device/authorize-confirm'
import { ConsentAgreementsPanel } from '@/components/legal/ConsentAgreementsPanel'
import { eicMessage } from '@/lib/eic-error-utils'
import { resolveApiError } from '@/lib/error-utils'
import { MfaEnrollmentRequiredCard } from '@/components/auth/mfa-enrollment-required-card'
import { SsoReauthPanel } from '@/components/auth/sso-reauth-panel'
import { strongReauthFactors } from '@/components/auth/use-reauth-factors'
import { publicConfigQueryOptions } from '@/data/query-options'
import { m } from '@/paraglide/messages'
import {
  realmPath,
  useCurrentSearch,
  useOptionalRouteParams,
  useResolvedRealmContext,
} from '@/lib/realm-routing'

// react-hooks/immutability forbids assigning window.location.href inside
// callbacks passed to hooks; route it through a module-level helper (same
// pattern as the login page).
function navigateExternally(url: string): void {
  window.location.href = url
}

export const Route = createFileRoute('/$realmId/auth/consent')({
  component: OAuthConsentPage,
  validateSearch: (search) => consentSearchSchema.parse(search),
  // NOTE: Authentication branching lives in the component, not __root.tsx —
  // this is the one /auth route that mounts FOR authenticated users (the
  // root guard exempts it), and it forwards anonymous and cross-realm
  // visitors to the login page with the OAuth continuation params preserved.
})

/**
 * Landing page for third-party Authorization Code + PKCE flows. The backend
 * `/authorize` redirects here because the navigation carries no Herald
 * credential (sessions are SPA-held Bearer tokens); this page is where the
 * three-way branch the flow needs actually happens:
 *
 * - anonymous, or a session minted for ANOTHER realm → forwarded to
 *   /auth/login with all params (the login page already completes the OAuth
 *   flow after a credential login; a cross-realm session cannot consent
 *   here — the backend enforces identity.realm_id == flow realm);
 * - authenticated in this realm + remembered grant (or first-party client)
 *   → silently approves and follows the redirect carrying the code;
 * - authenticated in this realm + no grant → shows the authorize/deny UI,
 *   then follows the redirect (deny arrives back as `error=access_denied`).
 */
export function OAuthConsentPage() {
  const router = useRouter()
  const routeParams = useOptionalRouteParams<{ realmId?: string }>(Route)
  const resolvedRealmContext = useResolvedRealmContext()
  const realmContext = routeParams.realmId
    ? { ...resolvedRealmContext, realmId: routeParams.realmId, isCustomDomain: false }
    : resolvedRealmContext
  const { realmId } = realmContext
  const search = useCurrentSearch<ConsentSearchParams>()
  const isAuthenticated = useIsAuthenticated()
  const sessionRealmId = useRealmId()
  // The consent endpoints enforce identity.realm_id == flow realm (403
  // otherwise), so a session minted for another realm — e.g. an admin-console
  // session arriving at a third-party realm's authorize — is functionally
  // anonymous here: forward it to this realm's login instead of probing
  // into the generic invalid-link dead end.
  const flowAuthenticated = isAuthenticated && sessionRealmId === realmId

  const { oauthParams, hasPartialOAuth } = validateOAuthParams(search)
  const { data: publicConfig } = useQuery(publicConfigQueryOptions(realmId))

  // Set when the backend legal consent gate blocks an approval: the pending
  // authorize state was NOT consumed, so recording consent and re-submitting
  // the decision completes the flow.
  const [consentAgreements, setConsentAgreements] = useState<LegalAgreementSummary[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  // Cross-app SSO re-auth (US-SP-008): the auth method fails the target app's
  // phone policy; the OAuth state is NOT consumed while pending, so a verified
  // ticket re-submits the same decision. `reauthAttempt` remounts the panel.
  const [reauthStep, setReauthStep] = useState(false)
  const [reauthAttempt, setReauthAttempt] = useState(0)
  const [reauthError, setReauthError] = useState<string | null>(null)
  // The verified ticket, kept across the legal-consent detour: on
  // consent_required the backend only stashes it (not consumed), so the
  // post-consent resubmit must carry it again — else a second factor prompt.
  const [verifiedReauthToken, setVerifiedReauthToken] = useState<string | null>(null)
  const [ticketFailed, setTicketFailed] = useState(false)
  const ticketStartedRef = useRef(false)

  // HTTP 302 callbacks (social OAuth, WeChat, SAML) hand off the authenticated session
  // via a single-use `consentTicket` because the SPA stores Bearer tokens rather than cookies.
  // Exchange it even when a same-realm session exists — the ticket's user (not the restored
  // session) must drive consent — and strip it from the URL before probing.
  useEffect(() => {
    const ticket = search.consentTicket
    if (!ticket || !oauthParams || ticketStartedRef.current) {
      return
    }
    ticketStartedRef.current = true
    const exchange = async () => {
      try {
        const response = await oauthConsentTicketExchange({
          path: { realmId },
          body: {
            ticket,
            oauthClientId: oauthParams.oauthClientId,
            redirectUri: oauthParams.redirectUri,
            state: oauthParams.state,
          },
        })
        if (response.error) throw response.error
        await completeLoginAfterOneTap(
          realmId,
          response.data,
          search.clientId ?? oauthParams.oauthClientId
        )
        await router.navigate({
          to: realmPath(realmContext, '/auth/consent'),
          params: { realmId },
          search: {
            ...(search.clientId ? { clientId: search.clientId } : {}),
            oauthClientId: oauthParams.oauthClientId,
            redirectUri: oauthParams.redirectUri,
            state: oauthParams.state,
          },
          replace: true,
        })
      } catch {
        setTicketFailed(true)
      }
    }
    void exchange()
    // eslint-disable-next-line react-hooks/exhaustive-deps -- single-shot ticket exchange: replaying on unrelated dep changes would re-consume a one-time ticket
  }, [search.consentTicket, flowAuthenticated])

  // Anonymous or cross-realm visitors: forward to the login page with every
  // continuation param preserved — the login form's post-login redirect
  // completes the OAuth flow. Idempotent under StrictMode double-effects.
  useEffect(() => {
    if (search.consentTicket && !ticketFailed && oauthParams) {
      return
    }
    if (!flowAuthenticated && !hasPartialOAuth && !oauthParams) {
      // No OAuth context at all: the plain login page is the right target.
      router.navigate({ to: realmPath(realmContext, '/auth/login'), params: { realmId } })
      return
    }
    if ((!flowAuthenticated || ticketFailed) && oauthParams) {
      // A failed ticket handoff cannot borrow the restored session: consent
      // must continue as the account that freshly logs in.
      router.navigate({
        to: realmPath(realmContext, '/auth/login'),
        params: { realmId },
        search: {
          ...(search.clientId ? { clientId: search.clientId } : {}),
          oauthClientId: oauthParams.oauthClientId,
          redirectUri: oauthParams.redirectUri,
          state: oauthParams.state,
          // Roots the __root guard's authenticated-bounce exemption: a
          // restored same-realm session must still reach this login form.
          ...(ticketFailed ? { consentTicketFailed: '1' } : {}),
        },
      })
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [flowAuthenticated, ticketFailed])

  // A ticket param marks a pending (or failed) session handoff: the probe
  // must not run against the restored session while it is unresolved.
  const ticketHandoff = !!search.consentTicket

  const probeQuery = useQuery({
    queryKey: ['oauth-consent-probe', realmId, oauthParams?.state],
    queryFn: async () => {
      if (!oauthParams) throw new Error('missing OAuth params')
      const response = await oauthConsentProbe({
        path: { realmId },
        query: {
          oauth_client_id: oauthParams.oauthClientId,
          redirect_uri: oauthParams.redirectUri,
          state: oauthParams.state,
        },
      })
      if (response.error) throw response.error
      return response.data
    },
    enabled: flowAuthenticated && !!oauthParams && !ticketHandoff,
    staleTime: Infinity,
    retry: false,
  })

  const decisionMutation = useMutation({
    mutationFn: async (input: { approved: boolean; reauthToken?: string }) => {
      if (!oauthParams) throw new Error('missing OAuth params')
      const response = await oauthConsentDecision({
        path: { realmId },
        body: {
          oauth_client_id: oauthParams.oauthClientId,
          redirect_uri: oauthParams.redirectUri,
          state: oauthParams.state,
          approved: input.approved,
          ...(input.reauthToken ? { reauth_token: input.reauthToken } : {}),
        },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: (data) => {
      if (data.status === 'consent_required' && data.agreements && data.agreements.length > 0) {
        setReauthStep(false)
        setConsentAgreements(data.agreements)
        return
      }
      if (data.status === 'reauth_required') {
        // Defensive backstop (probe race): a ticket-less approval is NOT
        // consumed — retry in the reauth step; denials are policy-free.
        setVerifiedReauthToken(null)
        setConsentAgreements(null)
        setReauthError(null)
        setReauthStep(true)
        setReauthAttempt((n) => n + 1)
        return
      }
      setConsentAgreements(null)
      if (data.redirect_to) {
        navigateExternally(data.redirect_to)
      } else {
        setError(m['oauth_consent.invalid_link']())
      }
    },
    onError: (err: unknown) => {
      // Ticket-class rejection (expired/consumed ticket): the OAuth state is
      // intact — stay in the reauth step with the expiry copy and a fresh panel.
      const ticketError = reauthStep ? resolveReauthTicketError(err) : null
      if (ticketError) {
        setReauthError(ticketError)
        setReauthAttempt((n) => n + 1)
        return
      }
      setError(getErrorMessage(err))
    },
  })

  const recordConsentMutation = useMutation({
    mutationFn: async (agreements: LegalAgreementSummary[]) => {
      const response = await recordConsent({
        body: {
          agreements: agreements.map((a) => ({
            agreement_type: a.agreement_type,
            version_id: a.version_id,
          })),
        },
      })
      if (response.error) throw response.error
    },
    onSuccess: () => {
      setConsentAgreements(null)
      decisionMutation.mutate({
        approved: true,
        ...(verifiedReauthToken ? { reauthToken: verifiedReauthToken } : {}),
      })
    },
    onError: (err: unknown) => {
      setError(getErrorMessage(err))
    },
  })

  // Auto-approve a remembered grant — UNLESS `reauthRequired`: silent approval
  // is forbidden until a non-phone factor re-verifies (US-SP-008). The ref
  // guards the double submission under React StrictMode re-runs.
  const autoApprovedRef = useRef(false)
  useEffect(() => {
    const probe = probeQuery.data
    if (!probe || probe.mfaEnrollmentRequired || autoApprovedRef.current) return
    if (!probe.consent_required && (probe.reauthRequired || probe.mfaRequired)) {
      autoApprovedRef.current = true
      setReauthStep(true)
      return
    }
    if (!probe.consent_required) {
      autoApprovedRef.current = true
      decisionMutation.mutate({ approved: true })
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [probeQuery.data])

  const probeMessage = eicMessage(resolveApiError(probeQuery.error).code)
  if (flowAuthenticated && probeQuery.data?.mfaEnrollmentRequired)
    return (
      <AuthPageWrapper>
        <MfaEnrollmentRequiredCard />
      </AuthPageWrapper>
    )
  const invalidLink = hasPartialOAuth || !oauthParams

  return (
    <AuthPageWrapper whiteLabel={publicConfig?.whiteLabel} realmName={publicConfig?.realmName}>
      <div className="w-full" data-testid="oauth-consent-card">
        <h1 data-testid="oauth-consent-title" className="text-xl font-semibold tracking-tight">
          {m['oauth_consent.title']()}
        </h1>
        <div className="mt-6">
          {error && (
            <div
              className="mb-4 p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
              data-testid="oauth-consent-error"
            >
              {error}
            </div>
          )}

          {invalidLink && !error && (
            <p className="text-sm text-muted-foreground text-center">
              {m['auth.oauth_params_incomplete']()}
            </p>
          )}

          {!invalidLink && !flowAuthenticated && (
            <p className="py-8 text-center text-muted-foreground">
              {m['oauth_consent.redirecting_to_login']()}
            </p>
          )}

          {!invalidLink && flowAuthenticated && probeQuery.isPending && (
            <p className="py-8 text-center text-muted-foreground">
              {m['oauth_consent.continuing']()}
            </p>
          )}

          {!invalidLink && flowAuthenticated && probeQuery.isError && !error && (
            <p
              className="py-4 text-center text-destructive text-sm"
              data-testid="oauth-consent-probe-error"
            >
              {probeMessage ? (
                <>
                  <span>{probeMessage}</span>
                  <button className="min-h-11 underline" onClick={() => probeQuery.refetch()}>
                    {m['common.retry']()}
                  </button>
                  <a href={realmPath(realmContext, '/user/apps')}>{m['eic.apps']()}</a>
                </>
              ) : (
                m['oauth_consent.invalid_link']()
              )}
            </p>
          )}

          {!invalidLink && flowAuthenticated && consentAgreements && (
            <ConsentAgreementsPanel
              realmId={realmId}
              agreements={consentAgreements}
              isPending={recordConsentMutation.isPending}
              title={m['oauth_consent.consent_title']()}
              description={m['oauth_consent.consent_description']()}
              agreeLabel={m['oauth_consent.agree_and_continue']()}
              declineLabel={m['oauth_consent.consent_cancel']()}
              onAgree={() => recordConsentMutation.mutate(consentAgreements)}
              onDecline={() => setConsentAgreements(null)}
              testIdPrefix="oauth-consent"
            />
          )}

          {!invalidLink &&
            flowAuthenticated &&
            reauthStep &&
            !consentAgreements &&
            probeQuery.data && (
              <div className="space-y-4">
                <div>
                  <h3 className="font-semibold" data-testid="sso-reauth-title">
                    {probeQuery.data.mfaRequired ? m['eic.step']() : m['reauth.sso_title']()}
                  </h3>
                  <p className="mt-1 text-sm text-muted-foreground">
                    {probeQuery.data.mfaRequired
                      ? m['reauth.step_description']()
                      : m['reauth.sso_description']()}
                  </p>
                </div>
                <SsoReauthPanel
                  key={reauthAttempt}
                  allowedFactors={strongReauthFactors(
                    probeQuery.data.allowedReauthFactors,
                    probeQuery.data.mfaRequired
                  )}
                  externalError={reauthError}
                  onVerified={(reauthToken) => {
                    setReauthError(null)
                    setVerifiedReauthToken(reauthToken)
                    decisionMutation.mutate({ approved: true, reauthToken })
                  }}
                  // Cancel backs out to the consent card when present; otherwise
                  // deny directly (denials are policy-free).
                  onCancel={() => {
                    setReauthError(null)
                    if (probeQuery.data?.consent_required) {
                      setReauthStep(false)
                    } else {
                      decisionMutation.mutate({ approved: false })
                    }
                  }}
                  isPending={decisionMutation.isPending}
                />
              </div>
            )}

          {!invalidLink &&
            flowAuthenticated &&
            probeQuery.data &&
            !consentAgreements &&
            !reauthStep && (
              <AuthorizeConfirm
                clientAppName={probeQuery.data.client_app_name}
                clientAppIconUrl={probeQuery.data.client_app_icon_url}
                // Optional increments: an older backend (or un-regenerated
                // SDK) leaves these undefined and the card degrades to the
                // legacy rendering.
                clientKind={probeQuery.data.clientKind}
                clientIdentifier={oauthParams.oauthClientId}
                resourceUri={probeQuery.data.resourceUri}
                requestedScopes={probeQuery.data.requestedScopes}
                grantedScopes={probeQuery.data.grantedScopes}
                onConfirm={(approved) => {
                  // Approving a policy-failing session must not fire
                  // ticket-less: enter the reauth step first. Drop any stale
                  // retained token — the fresh challenge defines the next one.
                  if (
                    approved &&
                    (probeQuery.data?.reauthRequired || probeQuery.data?.mfaRequired)
                  ) {
                    setReauthError(null)
                    setVerifiedReauthToken(null)
                    setReauthStep(true)
                    setReauthAttempt((n) => n + 1)
                    return
                  }
                  decisionMutation.mutate({ approved })
                }}
                isLoading={decisionMutation.isPending}
              />
            )}
        </div>
      </div>
    </AuthPageWrapper>
  )
}
