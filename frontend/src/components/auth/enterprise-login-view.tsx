import { useState, useRef, useEffect } from 'react'
import { useQuery } from '@tanstack/react-query'
import { enterpriseEntryOptions } from '@/data/query-options'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { TurnstileWidget } from './turnstile-widget'
import {
  orgLdapLogin,
  type TurnstileStatusResponse,
  type PendingCompleteResponse,
  type OrgLdapLoginResponse,
} from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { enterpriseError } from '@/lib/enterprise-identity'
import { realmPath } from '@/lib/realm-routing'
import { startSaml, samlReturnUrl } from '@/lib/enterprise-callback'
import type { LoginSearchParams } from '@/lib/schemas/search-params'
import { m } from '@/paraglide/messages'
import { EnterprisePendingChallenge } from './enterprise-pending-challenge'

interface Props {
  customDomain?: boolean
  realm: string
  org: string
  client: string
  search: LoginSearchParams
  challenge?: string
  error?: string
  navigate: (url: string) => void
  onSecondFactorRequired: (tempToken: string, factors: string[]) => void
  onSession: (
    tokens: { accessToken: string; refreshToken: string },
    redirectUrl?: string
  ) => Promise<void>
  turnstile?: TurnstileStatusResponse | null
}
export function EnterpriseLoginView({
  realm,
  customDomain = false,
  org,
  client,
  search,
  challenge,
  error,
  navigate,
  onSession,
  onSecondFactorRequired,
  turnstile,
}: Props) {
  const [token, setToken] = useState(challenge)
  const [failure, setFailure] = useState(error)
  const [cancelled, setCancelled] = useState(false)
  const [busy, setBusy] = useState(false)
  const [feedback, setFeedback] = useState('')
  const [captcha, setCaptcha] = useState('')
  const [attempt, setAttempt] = useState(0)
  const [completing, setCompleting] = useState(false)
  const live = useRef(true)
  useEffect(() => {
    live.current = true
    return () => {
      live.current = false
    }
  }, [])
  const entry = useQuery({
    ...enterpriseEntryOptions(realm, org, client, customDomain),
    enabled: !!org && !!client && !token && !failure && !cancelled,
  })
  const { redirectUri, state } = search
  // Establish the tab-local return context on the ACS origin before the
  // employee starts SAML. A custom domain cannot share sessionStorage.
  const origin = entry.data?.callbackOrigin
  const transfer =
    origin && origin !== location.origin && !failure && !token && !cancelled && redirectUri && state
      ? samlReturnUrl(
          origin,
          realmPath({ realmId: realm, isCustomDomain: false }, '/auth/login'),
          org,
          client,
          search
        ).href
      : null
  useEffect(() => {
    if (transfer) location.replace(transfer)
  }, [transfer])
  const complete = async (data: PendingCompleteResponse | OrgLdapLoginResponse) => {
    if (!live.current) return
    const step = 'nextStep' in data ? data.nextStep : data.status
    if ('challengeToken' in data && data.challengeToken) {
      setToken(data.challengeToken)
      return
    } else if (step === 'completed' || step === 'authenticated') {
      if (data.redirectUrl && !(client && data.accessToken && data.refreshToken)) {
        return navigate(data.redirectUrl)
      }
      if (client && data.accessToken && data.refreshToken) {
        setCompleting(true)
        try {
          await onSession(
            { accessToken: data.accessToken, refreshToken: data.refreshToken },
            data.redirectUrl ?? undefined
          )
          return
        } finally {
          setCompleting(false)
        }
      }
    }
    throw new Error()
  }
  function restart() {
    setToken(undefined)
    setFailure(undefined)
    setFeedback('')
    setAttempt((a) => a + 1)
    setCaptcha('')
    if (missingContext) setCancelled(true)
    else if (!token && !failure) void entry.refetch()
  }
  if (cancelled) return <p role="status">{m['login.enterprise.return']()}</p>
  const unavailable = failure || entry.data?.reasonCode
  const method = entry.data?.available ? entry.data.protocol : null
  const missingContext =
    !org || !client || !!redirectUri !== !!state || (method === 'saml' && !redirectUri)
  return (
    <section className="grid min-w-0 w-full gap-4 [overflow-wrap:anywhere] [&_button]:min-h-11 [&_button]:min-w-11 [&_button]:whitespace-normal [&_input]:min-h-11">
      {token && !failure ? (
        <EnterprisePendingChallenge
          key={token}
          realm={realm}
          token={token}
          onSecondFactorRequired={onSecondFactorRequired}
          complete={complete}
          restart={restart}
        />
      ) : failure || missingContext || entry.isError || (!entry.isPending && !method) ? (
        <>
          <p role="alert">
            {enterpriseError(unavailable || entry.error)?.() ?? m['login.enterprise.incomplete']()}
          </p>
          <Button onClick={restart}>{m['login.enterprise.restart']()}</Button>
        </>
      ) : entry.isPending || transfer ? (
        <p role="status">{m['common.loading']()}</p>
      ) : (
        <>
          <h1 className="text-xl font-semibold">{entry.data?.orgDisplayName}</h1>
          {method === 'saml' ? (
            <Button
              disabled={busy}
              onClick={() => {
                setBusy(true)
                try {
                  navigate(startSaml(realm, org, client, search))
                } catch {
                  setBusy(false)
                  setFailure('missing_context')
                }
              }}
            >
              {busy ? m['login.enterprise.checking']() : m['login.enterprise.saml']()}
            </Button>
          ) : (
            method === 'ldap' && (
              <form
                className="grid gap-4"
                onSubmit={async (e) => {
                  e.preventDefault()
                  if (busy) return
                  const form = e.currentTarget
                  const values = new FormData(form)
                  const password = form.elements.namedItem('password') as HTMLInputElement
                  password.value = ''
                  setBusy(true)
                  setFeedback('')
                  try {
                    const { data } = await orgLdapLogin({
                      throwOnError: true,
                      signal: AbortSignal.timeout(30000),
                      path: { realmId: realm, orgId: org },
                      body: {
                        clientId: client,
                        username: String(values.get('username')),
                        password: String(values.get('password')),
                        turnstileToken: captcha || undefined,
                        oauthClientId: redirectUri ? client : undefined,
                        redirectUri,
                        state,
                      },
                    })
                    await complete(data)
                  } catch (err) {
                    setFeedback(
                      enterpriseError(err)?.() ??
                        (resolveApiError(err).status === 503
                          ? m['enterprise_identity.org_ldap_unavailable']()
                          : m['login.enterprise.incomplete']())
                    )
                    setCaptcha('')
                    setAttempt((a) => a + 1)
                  } finally {
                    setBusy(false)
                  }
                }}
              >
                <p>{m['login.enterprise.ldap']()}</p>
                <label>
                  {m['auth.ldap.username_label']()}
                  <Input name="username" autoComplete="username" required disabled={busy} />
                </label>
                <label htmlFor="org-password">{m['auth.ldap.password_label']()}</label>
                <PasswordInput
                  id="org-password"
                  name="password"
                  autoComplete="current-password"
                  required
                  disabled={busy}
                  aria-invalid={!!feedback}
                  aria-describedby={feedback ? 'org-error' : undefined}
                />
                {turnstile?.enabled && turnstile.siteKey && (
                  <TurnstileWidget
                    key={attempt}
                    onError={() => setCaptcha('')}
                    siteKey={turnstile.siteKey}
                    onTokenChange={(v) => setCaptcha(v || '')}
                  />
                )}
                {feedback && (
                  <p id="org-error" role="alert">
                    {feedback}
                  </p>
                )}
                <Button disabled={busy || (!!turnstile?.enabled && !captcha)}>
                  {busy ? m['login.enterprise.checking']() : m['auth.ldap.submit']()}
                </Button>
              </form>
            )
          )}
        </>
      )}
      {busy && (
        <span role="status" className="sr-only">
          {m['login.enterprise.checking']()}
        </span>
      )}
      <Button
        variant="ghost"
        disabled={completing}
        onClick={() => {
          live.current = false
          setToken(undefined)
          setCancelled(true)
        }}
      >
        {m['login.enterprise.cancel']()}
      </Button>
    </section>
  )
}
