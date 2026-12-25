import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { z } from 'zod'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { TextField } from '@/components/shared/form-fields/text-field'
import { changeEmailRequest, type ReauthFactor } from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { emailSchema } from '@/lib/schemas/common'
import { useReauthFactors } from '@/components/auth/use-reauth-factors'
import { ReauthFactorForm } from '@/components/auth/reauth-factor-form'
import { m } from '@/paraglide/messages'

const EMAIL_FACTOR_LABELS: Record<ReauthFactor, () => string> = {
  password: m['profile.change_email_factor_password'],
  totp: m['profile.change_email_factor_totp'],
  passkey: m['profile.change_email_factor_passkey'],
}

type DialogStage = 'reauth' | 'email' | 'sent'

interface ChangeEmailDialogProps {
  currentEmail: string
  onClose: () => void
}

function requestFailureMessage(status: number | undefined): string {
  switch (status) {
    case 400:
      return m['profile.change_email_error_not_configured']()
    case 429:
      return m['profile.change_email_error_rate_limited']()
    default:
      return m['profile.change_email_error_send_failed']()
  }
}

export function ChangeEmailDialog({ currentEmail, onClose }: ChangeEmailDialogProps) {
  const realmId = useResolvedRealmId()
  const [stage, setStage] = useState<DialogStage>('reauth')
  const [reauthToken, setReauthToken] = useState<string | null>(null)
  const [stepError, setStepError] = useState<string | null>(null)
  const [sentTo, setSentTo] = useState<string | null>(null)
  // Last submitted address: a resend restart re-opens the email step pre-filled with it.
  const [lastEmail, setLastEmail] = useState('')

  const reauth = useReauthFactors({
    targetOperation: 'change_email',
    onVerified: (token) => {
      setReauthToken(token)
      setStepError(null)
      setStage('email')
    },
    copy: {
      verifyFailed: m['profile.change_email_error_verify_failed'],
      totpRequired: m['profile.change_email_totp_required'],
    },
  })

  // Every restart needs a fresh begin: challenge/factors are per-attempt and the previous ticket is consumed.
  const restartReauth = () => {
    setStage('reauth')
    reauth.restart()
  }

  const requestMutation = useMutation({
    mutationFn: (newEmail: string) =>
      changeEmailRequest({
        path: { realmId },
        body: { newEmail, reauthToken: reauthToken ?? '' },
      }),
    onSuccess: (response, newEmail) => {
      if (response.error) {
        const { status } = resolveApiError(response.error)
        if (status === 401 || status === 409) {
          // No email-conflict precheck on request (conflict surfaces at confirm), so a 409 here is always ticket-class.
          setReauthToken(null)
          setStepError(m['profile.change_email_error_reauth_needed']())
          restartReauth()
          return
        }
        setStepError(requestFailureMessage(status))
        return
      }
      setLastEmail(newEmail)
      setSentTo(newEmail)
      setStepError(null)
      setStage('sent')
    },
    onError: () => setStepError(m['profile.change_email_error_send_failed']()),
  })

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) onClose()
  }

  const shownError = stepError ?? reauth.error

  return (
    <Dialog open onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="change-email-dialog">
        <DialogHeader>
          <DialogTitle data-testid="change-email-dialog-title">
            {m['profile.change_email_dialog_title']()}
          </DialogTitle>
          <DialogDescription>{m['profile.change_email_dialog_description']()}</DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {shownError && (
            <Alert variant="destructive">
              <AlertDescription data-testid="change-email-error-message">
                {shownError}
              </AlertDescription>
            </Alert>
          )}

          {stage === 'reauth' && (reauth.phase === 'idle' || reauth.phase === 'loading') && (
            <p className="text-sm text-muted-foreground" data-testid="change-email-factor-loading">
              {m['profile.change_email_factor_loading']()}
            </p>
          )}

          {stage === 'reauth' && reauth.phase === 'no-factors' && (
            <p className="text-sm text-muted-foreground" data-testid="change-email-no-factors">
              {m['profile.change_email_no_factors']()}
            </p>
          )}

          {stage === 'reauth' && reauth.phase === 'begin-error' && (
            <div className="space-y-3">
              <p className="text-sm text-muted-foreground" data-testid="change-email-begin-error">
                {m['profile.change_email_begin_error']()}
              </p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="change-email-retry-button"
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
                testIdPrefix="change-email"
                labels={{
                  factors: EMAIL_FACTOR_LABELS,
                  passwordInput: m['profile.change_email_factor_password'],
                  totpInput: m['profile.change_email_factor_totp'],
                }}
                verifyButton={{
                  idle: m['profile.change_email_verify_button'],
                  pending: m['profile.change_email_verifying'],
                  spinner: true,
                }}
              />
            </div>
          )}

          {stage === 'email' && (
            <div className="space-y-4">
              <div
                className="rounded-md border bg-muted/40 px-3 py-2 text-sm text-muted-foreground"
                data-testid="change-email-verified-banner"
              >
                {m['profile.change_email_verified_as']({
                  factor: EMAIL_FACTOR_LABELS[reauth.selectedFactor](),
                })}
              </div>
              {/* Re-mounts per step entry: pre-fill via defaultValues (form.reset would race the next render). */}
              <EmailStep
                currentEmail={currentEmail}
                initialEmail={lastEmail}
                submitting={requestMutation.isPending}
                onSubmitEmail={(newEmail) => {
                  setStepError(null)
                  requestMutation.mutate(newEmail)
                }}
              />
            </div>
          )}

          {stage === 'sent' && (
            <div className="space-y-3" data-testid="change-email-sent-panel">
              <p className="text-sm">
                {m['profile.change_email_sent_notice']({ email: sentTo ?? '' })}
              </p>
              <p className="text-sm text-muted-foreground">
                {m['profile.change_email_old_mailbox_note']()}
              </p>
              <div className="flex gap-2">
                <Button
                  type="button"
                  variant="outline"
                  data-testid="change-email-resend-button"
                  onClick={() => {
                    setStepError(null)
                    restartReauth()
                  }}
                >
                  {m['profile.change_email_resend_button']()}
                </Button>
                <Button
                  type="button"
                  data-testid="change-email-done-button"
                  onClick={() => handleOpenChange(false)}
                >
                  {m['profile.change_email_done_button']()}
                </Button>
              </div>
            </div>
          )}
        </div>

        <div>
          <Button
            type="button"
            variant="outline"
            data-testid="change-email-cancel-button"
            onClick={() => handleOpenChange(false)}
            disabled={requestMutation.isPending || reauth.verifyPending}
          >
            {m['common.cancel']()}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  )
}

function EmailStep({
  currentEmail,
  initialEmail,
  submitting,
  onSubmitEmail,
}: {
  currentEmail: string
  initialEmail: string
  submitting: boolean
  onSubmitEmail: (newEmail: string) => void
}) {
  const form = useAppForm({
    schema: z.object({
      newEmail: emailSchema.refine(
        (value) => value.trim().toLowerCase() !== currentEmail.trim().toLowerCase(),
        { error: () => m['profile.change_email_error_same_email']() }
      ),
    }),
    defaultValues: { newEmail: initialEmail },
    onSubmit: async ({ value }) => onSubmitEmail(value.newEmail),
  })

  return (
    <AppForm>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          e.stopPropagation()
          form.handleSubmit()
        }}
        className="space-y-4"
      >
        <TextField
          form={form}
          name="newEmail"
          label={m['profile.change_email_new_email_label']()}
          type="email"
          required
          dataTestId="change-email-new-email-input"
        />
        <Button
          type="submit"
          data-testid="change-email-submit-button"
          disabled={submitting}
          loading={submitting}
        >
          {submitting
            ? m['profile.change_email_submitting']()
            : m['profile.change_email_submit_button']()}
        </Button>
      </form>
    </AppForm>
  )
}
