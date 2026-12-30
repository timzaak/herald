import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { enterprisePendingOptions } from '@/data/query-options'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  submitPendingEmail,
  verifyExistingAccount,
  verifyPendingEmailOtp,
  type PendingCompleteResponse,
} from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { enterpriseError } from '@/lib/enterprise-identity'
import { m } from '@/paraglide/messages'

interface Props {
  realm: string
  token: string
  complete: (data: PendingCompleteResponse) => Promise<void>
  onSecondFactorRequired: (tempToken: string, factors: string[]) => void
  restart: () => void
}
export function EnterprisePendingChallenge({
  realm,
  token,
  complete,
  restart,
  onSecondFactorRequired,
}: Props) {
  const query = useQuery(enterprisePendingOptions(realm, token))
  const [step, setStep] = useState<string>()
  const [email, setEmail] = useState('')
  const [masked, setMasked] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [wait, setWait] = useState(0)
  useEffect(() => {
    if (!wait) return
    const timer = setTimeout(() => setWait(wait - 1), 1000)
    return () => clearTimeout(timer)
  }, [wait])
  const current = step ?? query.data?.status
  const factors = query.data?.secondFactors
  useEffect(() => {
    if (factors?.length) onSecondFactorRequired(token, factors)
  }, [factors, token, onSecondFactorRequired])
  const entering = current === 'needs_email'
  const password = current === 'needs_existing_account_verification'
  const originalOtp = current === 'verify_existing_otp'
  const path = { challengeToken: token }
  async function submit(secret: string, resend = false) {
    if (busy) return
    setBusy(true)
    setError('')
    const request = { path, throwOnError: true as const, signal: AbortSignal.timeout(20000) }
    try {
      if (entering || (resend && !password && !originalOtp)) {
        const { data } = await submitPendingEmail({ ...request, body: { email } })
        setMasked(data.maskedEmail)
        const existing = data.nextStep === 'verify_existing_account'
        setStep(existing ? 'needs_existing_account_verification' : 'needs_email_otp')
        setWait(existing ? 0 : 60)
      } else if (password || originalOtp) {
        const { data } = await verifyExistingAccount({
          ...request,
          body: resend
            ? { method: 'send_existing_otp' }
            : password
              ? { method: 'password', password: secret }
              : { method: 'email_otp', code: secret },
        })
        if (data.nextStep === 'verify_existing_otp') {
          setStep(data.nextStep)
          setWait(60)
        } else await complete(data)
      } else {
        const { data } = await verifyPendingEmailOtp({ ...request, body: { code: secret } })
        await complete(data)
      }
    } catch (err) {
      setError(
        enterpriseError(err)?.() ??
          ((entering || resend) && (resolveApiError(err).status ?? 0) >= 500
            ? m['enterprise_identity.email_delivery_failed']()
            : m['login.enterprise.retry']())
      )
    } finally {
      setBusy(false)
    }
  }
  if (query.isPending || factors?.length) return <p role="status">{m['common.loading']()}</p>
  if (query.isError)
    return (
      <>
        <p role="alert">{enterpriseError(query.error)?.() ?? m['login.enterprise.incomplete']()}</p>
        <Button onClick={restart}>{m['login.enterprise.restart']()}</Button>
      </>
    )
  return (
    <>
      <h1 className="text-xl font-semibold">{query.data.orgDisplayName}</h1>
      <p role="status">{m['login.enterprise.pending']()}</p>
      {(password || originalOtp) && <p>{m['login.enterprise.existing']()}</p>}
      {!entering && <p>{masked || query.data.maskedEmail}</p>}
      <form
        className="grid gap-3"
        onSubmit={(e) => {
          e.preventDefault()
          const input = e.currentTarget.elements.namedItem('challenge') as HTMLInputElement
          void submit(input.value)
          if (!entering) input.value = ''
        }}
      >
        <label>
          {entering
            ? m['login.enterprise.email']()
            : password
              ? m['auth.login.password']()
              : m['login.enterprise.code']()}
          <Input
            key={current}
            name="challenge"
            type={entering ? 'email' : password ? 'password' : 'text'}
            autoComplete={entering ? 'email' : password ? 'current-password' : 'one-time-code'}
            defaultValue={entering ? email : ''}
            required
            disabled={busy}
            onChange={(e) => {
              if (entering) setEmail(e.target.value)
            }}
            aria-invalid={!!error}
            aria-describedby={error ? 'challenge-error' : undefined}
          />
        </label>
        {error && (
          <p role="alert" id="challenge-error">
            {error}
          </p>
        )}
        <Button type="submit" disabled={busy}>
          <span role="status">
            {busy
              ? m['login.enterprise.checking']()
              : entering
                ? m['login.enterprise.send']()
                : m['login.enterprise.verify']()}
          </span>
        </Button>
        {!entering && (password || originalOtp || !!email) && (
          <Button
            type="button"
            variant="outline"
            disabled={busy || wait > 0}
            onClick={() => void submit('', true)}
          >
            {password ? m['login.enterprise.send']() : m['login.enterprise.resend']()}
            <span aria-live="polite">{wait > 0 && wait}</span>
          </Button>
        )}
        {current === 'needs_email_otp' && (
          <Button
            variant="ghost"
            type="button"
            disabled={busy}
            onClick={() => {
              setStep('needs_email')
              setError('')
            }}
          >
            {m['login.enterprise.change']()}
          </Button>
        )}
      </form>
      {error && (
        <Button variant="outline" disabled={busy} onClick={restart}>
          {m['login.enterprise.restart']()}
        </Button>
      )}
    </>
  )
}
