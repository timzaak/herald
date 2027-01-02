import { requestFreshLogin } from '@/lib/saml-fresh-login'
import { createFileRoute, useRouter } from '@tanstack/react-router'
import { useMutation, useQuery } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import {
  abortPassiveSamlIdpTransaction,
  probeSamlIdpTransaction,
  decideSamlIdpTransaction,
  recordConsent,
  type LegalAgreementSummary,
} from '@/lib/api-generated'
import { handleApiResponse } from '@/lib/api-utils'
import { useIsAuthenticated, useRealmId } from '@/stores/auth-store'
import { realmPath, useResolvedRealmContext, useCurrentSearch } from '@/lib/realm-routing'
import { samlContinueSearchSchema } from '@/lib/schemas/search-params'
import { httpsUrl } from '@/lib/schemas/identity-center'
import { resolveApiError } from '@/lib/error-utils'
import { eicMessage } from '@/lib/eic-error-utils'
import { AuthPageWrapper } from '@/components/auth/auth-page-wrapper'
import { SsoReauthPanel } from '@/components/auth/sso-reauth-panel'
import { strongReauthFactors } from '@/components/auth/use-reauth-factors'
import { MfaEnrollmentRequiredCard } from '@/components/auth/mfa-enrollment-required-card'
import { ConsentAgreementsPanel } from '@/components/legal/ConsentAgreementsPanel'
import {
  SamlDisclosureConfirmCard,
  SamlAutoPostForm,
} from '@/components/auth/saml-disclosure-confirm-card'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

export const Route = createFileRoute('/$realmId/auth/saml-continue')({
  validateSearch: (s) => samlContinueSearchSchema.parse(s),
  component: SamlContinuePage,
})

export function SamlContinuePage() {
  const realm = useResolvedRealmContext()
  const search = useCurrentSearch<{ tx?: string; error?: string; passive?: string }>()
  const session = useRealmId()
  const authenticated = useIsAuthenticated() && session === realm.realmId
  const tx = search.tx
  return (
    <AuthPageWrapper>
      <div className="space-y-5 min-w-0">
        {search.error != null || !tx || !/^[\w-]+$/.test(tx) ? (
          <p role="alert">{eicMessage(search.error) ?? m['eic.restart']()}</p>
        ) : (
          <Transaction
            key={[realm.realmId, tx, authenticated, search.passive].join(':')}
            realmId={realm.realmId}
            txId={tx}
            authenticated={authenticated}
            passive={String(search.passive) === '1'}
          />
        )}
        <a
          className="inline-flex min-h-11 items-center underline"
          href={realmPath(realm, '/user/apps')}
        >
          {m['eic.apps']()}
        </a>
      </div>
    </AuthPageWrapper>
  )
}

function Transaction({
  realmId,
  txId,
  authenticated,
  passive,
}: {
  realmId: string
  txId: string
  authenticated: boolean
  passive: boolean
}) {
  const realm = useResolvedRealmContext()
  const router = useRouter()
  const path = { realmId, txId }
  const [ticket, setTicket] = useState<string>()
  const [cancelled, setCancelled] = useState(false)
  const login =
    realmPath(realm, '/auth/login') +
    '?' +
    new URLSearchParams({ redirect: '/auth/saml-continue?tx=' + txId })
  const started = useRef(false)
  const { mutate: abort, ...aborted } = useMutation({
    mutationFn: async () => handleApiResponse(await abortPassiveSamlIdpTransaction({ path })),
    retry: false,
    gcTime: 0,
  })
  useEffect(() => {
    if (authenticated || started.current) return
    started.current = true
    if (passive) abort()
    else window.location.replace(login)
  }, [authenticated, passive, abort, login])
  const probe = useQuery({
    queryKey: ['saml-idp', realmId, txId],
    queryFn: async () => handleApiResponse(await probeSamlIdpTransaction({ path })),
    enabled: authenticated,
    retry: false,
    gcTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  })
  const legal = useMutation({
    mutationFn: async (items: LegalAgreementSummary[]) => {
      const r = await recordConsent({
        body: {
          agreements: items.map(({ agreement_type, version_id }) => ({
            agreement_type,
            version_id,
          })),
        },
      })
      if (r.error) throw r.error
    },
    onSuccess: () => probe.refetch(),
  })
  // Retry must replay the same choice: re-sending an approval after a failed
  // decline would disclose attributes the user just refused to share.
  const lastApproved = useRef(true)
  const auto = useRef(false)
  const [reauthAttempt, setReauthAttempt] = useState(0)
  const { mutate: decide, ...decision } = useMutation({
    mutationFn: async (approved: boolean) => {
      lastApproved.current = approved
      return handleApiResponse(
        await decideSamlIdpTransaction({
          path,
          body: { approved, ...(approved && ticket ? { reauthToken: ticket } : {}) },
        })
      )
    },
    onError: (error) => {
      // The 120s reauth ticket can lapse while the user reads the disclosure;
      // a dead ticket restarts verification instead of retrying itself.
      if (ticket && resolveApiError(error).status === 401) {
        setTicket(undefined)
        setReauthAttempt((n) => n + 1)
        auto.current = false
      }
    },
    retry: false,
    gcTime: 0,
  })
  const p = probe.data
  // A 401 decision failure is an expired ticket handled by onError above;
  // surfacing it as a hard error would only offer an unworking retry.
  const ticketFailed = decision.isError && resolveApiError(decision.error).status === 401
  const failed = ticketFailed ? undefined : (probe.error ?? decision.error ?? aborted.error)
  const verified = !!ticket || (!p?.mfaRequired && !p?.reauthRequired)
  const ready =
    p?.status === 'ready_to_decide' &&
    p.realmId === realmId &&
    p.txId === txId &&
    !p.forceFreshLoginRequired &&
    !p.mfaEnrollmentRequired &&
    !p.legalConsentRequired &&
    !cancelled &&
    !failed &&
    !probe.isFetching
  useEffect(() => {
    if (ready && verified && !p.disclosureConfirmationRequired && !auto.current) {
      auto.current = true
      decide(true)
    }
  }, [ready, verified, p, decide])
  const code = resolveApiError(failed).code
  if (cancelled || decision.data?.status === 'denied')
    return <p role="status">{m['eic.declined']()}</p>
  // A terminal passive_error must reach the SP before the fresh-login branch:
  // the backend has already consumed the transaction, so the login link
  // cannot resume it and the SP would never receive its NoPassive response.
  const post =
    aborted.data ?? (p?.status === 'passive_error' ? p.passiveErrorForm : decision.data?.formPost)
  if (post && httpsUrl.safeParse(post.acsUrl).success && post.samlResponse)
    return <SamlAutoPostForm payload={post} />
  if (code === 'EIC_SAML_FRESH_LOGIN_REQUIRED' || (!failed && p?.forceFreshLoginRequired))
    return (
      <a
        className="flex min-h-11 underline"
        href={login}
        onClick={(event) => {
          event.preventDefault()
          requestFreshLogin(realmId, txId)
          void router.navigate({ href: login })
        }}
      >
        {m['eic.fresh']()}
      </a>
    )
  if (failed)
    return (
      <div role="alert">
        {eicMessage(code) ?? m['eic.restart']()}
        {probe.isError && code === 'EIC_PROVISIONING_PENDING' && (
          <Button className="min-h-11" onClick={() => probe.refetch()}>
            {m['eic.refresh']()}
          </Button>
        )}
        {/* A failed auto-decide leaves the transaction pending server-side;
            without a retry the only way forward is a full page reload. */}
        {decision.isError && (
          <Button className="min-h-11" onClick={() => decide(lastApproved.current)}>
            {m['common.retry']()}
          </Button>
        )}
      </div>
    )
  if (
    decision.data ||
    aborted.data ||
    (p &&
      (!authenticated ||
        p.realmId !== realmId ||
        p.txId !== txId ||
        p.status !== 'ready_to_decide'))
  )
    return <p role="alert">{m['eic.restart']()}</p>
  if (!p || probe.isFetching) return <p role="status">{m['eic.loading']()}</p>
  if (p.mfaEnrollmentRequired) return <MfaEnrollmentRequiredCard />
  if (p.legalConsentRequired)
    return (
      <>
        {legal.isError && <p role="alert">{m['eic.loadError']()}</p>}
        <ConsentAgreementsPanel
          realmId={realmId}
          agreements={p.pendingAgreements}
          isPending={legal.isPending || decision.isPending}
          title={m['oauth_consent.consent_title']()}
          description={m['oauth_consent.consent_description']()}
          agreeLabel={m['oauth_consent.agree_and_continue']()}
          declineLabel={m['oauth_consent.consent_cancel']()}
          onAgree={() => legal.mutate(p.pendingAgreements)}
          onDecline={() => decide(false)}
          testIdPrefix="saml"
        />
      </>
    )
  if (!verified)
    return (
      <SsoReauthPanel
        key={reauthAttempt}
        allowedFactors={strongReauthFactors(p.allowedReauthFactors, p.mfaRequired)}
        onVerified={setTicket}
        onCancel={() => setCancelled(true)}
      />
    )
  if (p.disclosureConfirmationRequired)
    return <SamlDisclosureConfirmCard probe={p} pending={decision.isPending} decide={decide} />
  return <p role="status">{m['eic.loading']()}</p>
}
