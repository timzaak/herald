import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { OtpCodeInput } from '@/components/shared'
import { useCountdown } from '@/hooks/use-countdown'
import { userPhoneBindConfirm, userPhoneBindSend } from '@/lib/api-generated'
import { resolveApiError, getErrorMessage } from '@/lib/error-utils'
import { queryKeys } from '@/data/query-options'
import { phoneDisabledForClientMessage } from '@/components/profile/phone-disabled-for-client'
import { PHONE_FACTOR_LABELS, useReauthFactors } from '@/components/auth/use-reauth-factors'
import { ReauthFactorForm } from '@/components/auth/reauth-factor-form'
import { m } from '@/paraglide/messages'

const CODE_LENGTH = 6

type DialogStage = 'reauth' | 'phone' | 'code' | 'done'

interface ChangePhoneDialogProps {
  currentMaskedPhone: string | null
  onClose: () => void
}

export function ChangePhoneDialog({ currentMaskedPhone, onClose }: ChangePhoneDialogProps) {
  const queryClient = useQueryClient()
  const [stage, setStage] = useState<DialogStage>('reauth')
  const [phone, setPhone] = useState('')
  const [reauthToken, setReauthToken] = useState<string | null>(null)
  const [stepError, setStepError] = useState<string | null>(null)
  // Backend-derived masked number shown on the code step; never computed here.
  const [maskedPhone, setMaskedPhone] = useState<string | null>(null)
  // Last submitted phone: a resend restart re-opens the phone step pre-filled with it.
  const [lastPhone, setLastPhone] = useState('')
  const [code, setCode] = useState('')
  const { countdown, startCountdown, clearCountdown } = useCountdown()

  const reauth = useReauthFactors({
    targetOperation: 'change_phone',
    onVerified: (token) => {
      setReauthToken(token)
      setStepError(null)
      setStage('phone')
    },
    copy: {
      verifyFailed: m['profile.phone_error_verify_failed'],
      totpRequired: m['profile.phone_totp_required'],
    },
  })

  // Every restart needs a fresh begin: challenge/factors are per-attempt and the previous ticket is consumed.
  const restartReauth = () => {
    setCode('')
    clearCountdown()
    setStage('reauth')
    reauth.restart()
  }

  const sendMutation = useMutation({
    mutationFn: (phone: string) =>
      userPhoneBindSend({ body: { phone, reauthToken: reauthToken ?? '' } }),
    onSuccess: (response, phone) => {
      if (response.error) {
        const failure = resolveApiError(response.error)
        const disabled = phoneDisabledForClientMessage(failure, queryClient)
        if (disabled !== null) {
          setStepError(disabled)
          return
        }
        if (failure.status === 401 || failure.status === 409) {
          // Both 409 variants burn the single-use ticket (consumed before the occupancy precheck),
          // so every 401/409 restarts the reauth; the message distinguishes occupancy from ticket-class.
          setReauthToken(null)
          setStepError(
            failure.code === 'phone_already_in_use'
              ? m['profile.phone_error_in_use']()
              : m['profile.phone_error_reauth_needed']()
          )
          restartReauth()
          return
        }
        if (failure.status === 429) {
          setStepError(m['profile.phone_error_rate_limited']())
          return
        }
        if (failure.status === 502) {
          // SMS upstream send failure: the channel is down/misconfigured, so
          // "try again later" alone would send users into futile retries.
          setStepError(m['profile.phone_error_sms_unavailable']())
          return
        }
        setStepError(getErrorMessage(response.error))
        return
      }
      setLastPhone(phone)
      setMaskedPhone(response.data?.maskedPhone ?? null)
      setStepError(null)
      setCode('')
      setStage('code')
      startCountdown(response.data?.expiresInSeconds ?? 0)
    },
    onError: () => setStepError(m['profile.phone_error_send_failed']()),
  })

  const confirmMutation = useMutation({
    mutationFn: (payload: { phone: string; code: string }) =>
      userPhoneBindConfirm({ body: { phone: payload.phone, code: payload.code } }),
    onSuccess: (response) => {
      if (response.error) {
        const failure = resolveApiError(response.error)
        const disabled = phoneDisabledForClientMessage(failure, queryClient)
        if (disabled !== null) {
          setStepError(disabled)
          return
        }
        if (failure.status === 409) {
          // Occupancy conflict: a concurrent bind race landed first; retry with a different number.
          setStepError(m['profile.phone_error_in_use']())
          return
        }
        if (failure.status === 429) {
          setStepError(m['profile.phone_error_rate_limited']())
          return
        }
        setStepError(getErrorMessage(response.error))
        return
      }
      setMaskedPhone(response.data?.maskedPhone ?? null)
      setStepError(null)
      clearCountdown()
      // Binding changed: refresh the Security-page gating matrix immediately.
      void queryClient.invalidateQueries({ queryKey: queryKeys.userPhoneStatus() })
      setStage('done')
    },
    // Confirm sends no code; onError is only client-side faults (HTTP errors arrive via response.error).
    onError: () => setStepError(m['error.generic']()),
  })

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) onClose()
  }

  const handleSendCode = () => {
    setStepError(null)
    sendMutation.mutate(phone.trim())
  }

  const handleConfirmCode = () => {
    if (code.length !== CODE_LENGTH) return
    setStepError(null)
    confirmMutation.mutate({ phone: lastPhone, code })
  }

  const shownError = stepError ?? reauth.error
  const isRebind = currentMaskedPhone !== null

  return (
    <Dialog open onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="phone-bind-dialog">
        <DialogHeader>
          <DialogTitle data-testid="phone-bind-dialog-title">
            {isRebind
              ? m['profile.phone_rebind_dialog_title']()
              : m['profile.phone_bind_dialog_title']()}
          </DialogTitle>
          <DialogDescription>{m['profile.phone_bind_dialog_description']()}</DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {shownError && (
            <Alert variant="destructive">
              <AlertDescription data-testid="phone-bind-error-message">
                {shownError}
              </AlertDescription>
            </Alert>
          )}

          {stage === 'reauth' && (reauth.phase === 'idle' || reauth.phase === 'loading') && (
            <p className="text-sm text-muted-foreground" data-testid="phone-bind-factor-loading">
              {m['profile.change_email_factor_loading']()}
            </p>
          )}

          {stage === 'reauth' && reauth.phase === 'no-factors' && (
            <p className="text-sm text-muted-foreground" data-testid="phone-bind-no-factors">
              {m['profile.change_email_no_factors']()}
            </p>
          )}

          {stage === 'reauth' && reauth.phase === 'begin-error' && (
            <div className="space-y-3">
              <p className="text-sm text-muted-foreground" data-testid="phone-bind-begin-error">
                {m['profile.change_email_begin_error']()}
              </p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="phone-bind-retry-button"
                onClick={() => {
                  setStepError(null)
                  reauth.begin()
                }}
                disabled={reauth.beginPending}
              >
                {m['common.retry']()}
              </Button>
            </div>
          )}

          {stage === 'reauth' && reauth.phase === 'ready' && (
            <div className="space-y-4">
              <ReauthFactorForm
                reauth={reauth}
                testIdPrefix="phone-bind"
                labels={{
                  factors: PHONE_FACTOR_LABELS,
                  passwordInput: m['profile.phone_factor_password'],
                  totpInput: m['profile.phone_factor_totp'],
                }}
                verifyButton={{
                  idle: m['profile.phone_verify_factor_button'],
                  pending: m['profile.phone_verifying_factor'],
                  spinner: true,
                }}
              />
            </div>
          )}

          {stage === 'phone' && (
            <div className="space-y-4">
              <div
                className="rounded-md border bg-muted/40 px-3 py-2 text-sm text-muted-foreground"
                data-testid="phone-bind-verified-banner"
              >
                {m['profile.phone_verified_as']({
                  factor: PHONE_FACTOR_LABELS[reauth.selectedFactor](),
                })}
              </div>
              <div className="space-y-2">
                <Label htmlFor="phone-bind-phone-input">
                  {m['profile.phone_new_phone_label']()}
                </Label>
                <Input
                  id="phone-bind-phone-input"
                  type="tel"
                  autoComplete="tel"
                  value={phone}
                  onChange={(e) => setPhone(e.target.value)}
                  disabled={sendMutation.isPending}
                  data-testid="phone-bind-phone-input"
                />
                <p className="text-xs text-muted-foreground">{m['profile.phone_input_hint']()}</p>
              </div>
            </div>
          )}

          {stage === 'code' && (
            <div className="space-y-4" data-testid="phone-bind-code-step">
              <div>
                <p className="text-sm text-muted-foreground">
                  {m['profile.phone_code_description']({ maskedPhone: maskedPhone ?? '' })}
                </p>
              </div>
              <div>
                <Label htmlFor="phone-bind-code-input">{m['profile.phone_code_label']()}</Label>
                <OtpCodeInput
                  value={code}
                  onChange={setCode}
                  numInputs={CODE_LENGTH}
                  testIdBase="phone-bind-code"
                  ariaLabel={m['profile.phone_code_label']()}
                />
              </div>
              <div className="flex items-center gap-2 text-sm">
                {countdown !== null ? (
                  <span className="text-muted-foreground" data-testid="phone-bind-resend-countdown">
                    {m['profile.phone_resend_in']({ countdown })}
                  </span>
                ) : (
                  <Button
                    type="button"
                    variant="link"
                    className="h-auto p-0"
                    disabled={sendMutation.isPending || confirmMutation.isPending}
                    data-testid="phone-bind-resend-btn"
                    onClick={() => {
                      // bind/send consumes the single-use ticket every call; resend restarts the reauth.
                      setStepError(null)
                      restartReauth()
                    }}
                  >
                    {m['profile.phone_resend']()}
                  </Button>
                )}
              </div>
            </div>
          )}

          {stage === 'done' && (
            <div className="space-y-3" data-testid="phone-bind-done-panel">
              <p className="text-sm">
                {m['profile.phone_bind_done']({ maskedPhone: maskedPhone ?? '' })}
              </p>
            </div>
          )}
        </div>

        {/* Footer actions follow the sitewide DialogFooter convention (right-aligned row).
            Each pending flag can only be true in its own stage, so one cancel button with
            the union of all three matches the per-stage disabled expressions. */}
        <DialogFooter>
          {stage === 'code' && (
            <Button
              type="button"
              variant="ghost"
              data-testid="phone-bind-back-to-phone-button"
              onClick={() => {
                setCode('')
                setStepError(null)
                clearCountdown()
                setStage('phone')
              }}
              disabled={sendMutation.isPending || confirmMutation.isPending}
            >
              {m['profile.phone_back_to_phone']()}
            </Button>
          )}
          {stage !== 'done' && (
            <Button
              type="button"
              variant="outline"
              data-testid="phone-bind-cancel-button"
              onClick={() => handleOpenChange(false)}
              disabled={reauth.verifyPending || sendMutation.isPending || confirmMutation.isPending}
            >
              {m['common.cancel']()}
            </Button>
          )}
          {stage === 'phone' && (
            <Button
              type="button"
              data-testid="phone-bind-send-btn"
              onClick={handleSendCode}
              disabled={sendMutation.isPending || phone.trim().length === 0}
              loading={sendMutation.isPending}
            >
              {sendMutation.isPending
                ? m['profile.phone_sending']()
                : m['profile.phone_send_code']()}
            </Button>
          )}
          {stage === 'code' && (
            <Button
              type="button"
              disabled={code.length !== CODE_LENGTH || confirmMutation.isPending}
              data-testid="phone-bind-confirm-btn"
              onClick={handleConfirmCode}
              loading={confirmMutation.isPending}
            >
              {confirmMutation.isPending
                ? m['profile.phone_verifying']()
                : m['profile.phone_confirm_bind']()}
            </Button>
          )}
          {stage === 'done' && (
            <Button
              type="button"
              data-testid="phone-bind-done-button"
              onClick={() => handleOpenChange(false)}
            >
              {m['profile.phone_done_button']()}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
