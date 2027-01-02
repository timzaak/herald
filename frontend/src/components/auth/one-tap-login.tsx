/**
 * Google One Tap: `google.accounts.id.initialize` may run at most once per page
 * load (guarded). Degradation is silent and expected (PRD §7) — script failure
 * or Google declining the prompt reports `onUnavailable`; never an error/toast.
 */
import { useEffect, useRef } from 'react'
import { toast } from 'sonner'
import { useScript } from '@/hooks/use-script'
import { useOneTapLoginMutation } from '@/components/auth/one-tap-mutations'
import { getErrorMessage } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'
import type { OneTapDirectResponse } from '@/lib/api-generated'

const GIS_SCRIPT_SRC = 'https://accounts.google.com/gsi/client'

export interface OneTapLoginProps {
  realmId: string
  clientId: string
  googleClientId: string
  onSuccess: (tokenResponse: OneTapDirectResponse) => void
  /** One Tap cannot be offered; parent should hide this entry. */
  onUnavailable?: () => void
}

export function OneTapLogin({
  realmId,
  clientId,
  googleClientId,
  onSuccess,
  onUnavailable,
}: OneTapLoginProps) {
  const status = useScript(GIS_SCRIPT_SRC)
  // `initialize` runs at most once per page load; guard against effect re-runs.
  const promptedRef = useRef(false)

  const oneTapMutation = useOneTapLoginMutation({
    realmId,
    clientId,
    onSuccess: (tokenResponse) => {
      onSuccess(tokenResponse)
    },
    onError: (error) => {
      const message = getErrorMessage(error)
      toast.error(`${m['auth.login.one_tap_failed']()}: ${message}`)
    },
  })

  // Latest mutate fn via ref so the initialize callback stays referentially stable yet calls the freshest mutation.
  const mutateRef = useRef(oneTapMutation.mutate)
  useEffect(() => {
    mutateRef.current = oneTapMutation.mutate
  })

  useEffect(() => {
    if (status !== 'ready') return
    if (promptedRef.current) return
    const google = window.google
    if (!google) {
      onUnavailable?.()
      return
    }
    if (!globalThis.crypto?.randomUUID) {
      onUnavailable?.()
      return
    }
    promptedRef.current = true
    let nonce: string | undefined = crypto.randomUUID()
    google.accounts.id.initialize({
      client_id: googleClientId,
      nonce,
      callback: ({ credential }) => {
        if (!nonce) return
        const attempt = nonce
        nonce = undefined
        mutateRef.current({ credential, nonce: attempt })
      },
    })
    google.accounts.id.prompt()
    // `googleClientId` is captured on purpose: no recovery after init (once-per-load).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [status])

  if (status === 'error') {
    // Fires once even though the parent may re-render through this terminal branch.
    return <UnavailableReporter onUnavailable={onUnavailable} />
  }

  return <div data-testid="one-tap-container" aria-hidden="true" />
}

/** Fires `onUnavailable` exactly once on mount. */
function UnavailableReporter({ onUnavailable }: { onUnavailable?: () => void }) {
  const firedRef = useRef(false)
  useEffect(() => {
    if (firedRef.current) return
    firedRef.current = true
    onUnavailable?.()
  }, [onUnavailable])
  return null
}
