import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { userPhoneUnbind } from '@/lib/api-generated'
import { resolveApiError, getErrorMessage } from '@/lib/error-utils'
import { queryKeys } from '@/data/query-options'
import { phoneDisabledForClientMessage } from '@/components/profile/phone-disabled-for-client'
import { PHONE_FACTOR_LABELS, useReauthFactors } from '@/components/auth/use-reauth-factors'
import { ReauthFactorForm } from '@/components/auth/reauth-factor-form'
import { m } from '@/paraglide/messages'

type DialogStage = 'confirm' | 'done'

interface PhoneUnbindDialogProps {
  maskedPhone: string
  onClose: () => void
}

export function PhoneUnbindDialog({ maskedPhone, onClose }: PhoneUnbindDialogProps) {
  const queryClient = useQueryClient()
  const [stage, setStage] = useState<DialogStage>('confirm')
  const [stepError, setStepError] = useState<string | null>(null)

  const reauth = useReauthFactors({
    targetOperation: 'remove_phone',
    beginOnMount: false,
    onBeginFailure: (kind) =>
      setStepError(
        kind === 'no-factors' ? m['profile.change_email_no_factors']() : m['reauth.failed']()
      ),
    onVerified: (token) => unbindMutation.mutate(token),
    copy: {
      verifyFailed: m['profile.phone_error_verify_failed'],
      totpRequired: m['profile.phone_totp_required'],
    },
  })

  const unbindMutation = useMutation({
    mutationFn: (reauthToken: string) => userPhoneUnbind({ body: { reauthToken } }),
    onSuccess: (response) => {
      if (response.error) {
        const failure = resolveApiError(response.error)
        const disabled = phoneDisabledForClientMessage(failure, queryClient)
        if (disabled !== null) {
          setStepError(disabled)
          return
        }
        if (failure.status === 401 || failure.status === 409) {
          // stepError intentionally kept: the message tells the user to verify
          // again while the factor form restarts beneath it.
          setStepError(m['profile.phone_error_reauth_needed']())
          reauth.restart()
          return
        }
        setStepError(getErrorMessage(response.error))
        return
      }
      // Binding gone: refresh the Security-page gating matrix immediately.
      void queryClient.invalidateQueries({ queryKey: queryKeys.userPhoneStatus() })
      setStepError(null)
      setStage('done')
    },
    // Unbind sends no code; onError is only client-side faults (HTTP errors arrive via response.error).
    onError: () => setStepError(m['error.generic']()),
  })

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) onClose()
  }

  const shownError = stepError ?? reauth.error

  return (
    <Dialog open onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-[425px]" data-testid="phone-unbind-dialog">
        <DialogHeader>
          <DialogTitle data-testid="phone-unbind-dialog-title">
            {m['profile.phone_unbind_dialog_title']()}
          </DialogTitle>
          <DialogDescription>{m['profile.phone_unbind_dialog_description']()}</DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {shownError && (
            <Alert variant="destructive">
              <AlertDescription data-testid="phone-unbind-error-message">
                {shownError}
              </AlertDescription>
            </Alert>
          )}

          {stage === 'confirm' && reauth.phase !== 'ready' && (
            <div className="space-y-4">
              <p className="text-sm">{m['profile.phone_unbind_warning']({ maskedPhone })}</p>
              <div className="flex gap-2">
                <Button
                  type="button"
                  variant="outline"
                  className="flex-1"
                  data-testid="phone-unbind-cancel-button"
                  onClick={() => handleOpenChange(false)}
                >
                  {m['common.cancel']()}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  className="flex-1"
                  data-testid="confirm-unbind-phone-button"
                  onClick={() => {
                    setStepError(null)
                    reauth.begin()
                  }}
                  disabled={reauth.beginPending}
                  loading={reauth.beginPending}
                >
                  {m['profile.phone_unbind_confirm']()}
                </Button>
              </div>
            </div>
          )}

          {stage === 'confirm' && reauth.phase === 'ready' && (
            <div className="space-y-4">
              <ReauthFactorForm
                reauth={reauth}
                testIdPrefix="phone-unbind"
                labels={{
                  factors: PHONE_FACTOR_LABELS,
                  passwordInput: m['profile.phone_factor_password'],
                  totpInput: m['profile.phone_factor_totp'],
                }}
                verifyButton={{
                  idle: m['profile.phone_verify_factor_button'],
                  pending: m['profile.phone_verifying_factor'],
                  variant: 'destructive',
                  spinner: true,
                }}
              />
            </div>
          )}

          {stage === 'done' && (
            <div className="space-y-3" data-testid="phone-unbind-done-panel">
              <p className="text-sm">{m['profile.phone_unbind_done']()}</p>
              <Button
                type="button"
                data-testid="phone-unbind-done-button"
                onClick={() => handleOpenChange(false)}
              >
                {m['profile.phone_done_button']()}
              </Button>
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
