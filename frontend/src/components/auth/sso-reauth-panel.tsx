import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { m } from '@/paraglide/messages'
import { PHONE_FACTOR_LABELS, useReauthFactors } from './use-reauth-factors'
import { ReauthFactorForm } from './reauth-factor-form'

// Shared cross-app SSO re-auth UI (US-SP-008): one factor machine serves the
// consent-page panel and the __root switch-client dialog. Only non-phone
// factors — a phone-authenticated session must never re-verify via phone.

export interface SsoReauthPanelProps {
  /** Called with the one-time `sso_reauth` ticket after a factor verifies. */
  onVerified: (reauthToken: string) => void
  onCancel?: () => void
  /** Downstream failure (e.g. an expired ticket rejected on submit) shown in the shared error region. */
  allowedFactors?: readonly string[]
  externalError?: string | null
  isPending?: boolean
}

export function SsoReauthPanel({
  allowedFactors,
  onVerified,
  onCancel,
  externalError,
  isPending = false,
}: SsoReauthPanelProps) {
  const reauth = useReauthFactors({
    targetOperation: 'sso_reauth',
    allowedFactors,
    onVerified,
    copy: {
      verifyFailed: m['profile.phone_error_verify_failed'],
      totpRequired: m['profile.phone_totp_required'],
    },
  })
  const shownError = externalError ?? reauth.error

  return (
    <div className="space-y-4" data-testid="sso-reauth-panel">
      {shownError && (
        <div
          className="p-3 bg-destructive/10 border border-destructive/20 rounded text-destructive text-sm"
          data-testid="sso-reauth-error-message"
        >
          {shownError}
        </div>
      )}

      {(reauth.phase === 'idle' || reauth.phase === 'loading') && (
        <p className="text-sm text-muted-foreground" data-testid="sso-reauth-loading">
          {m['reauth.sso_verifying']()}
        </p>
      )}

      {reauth.phase === 'no-factors' && (
        <div className="space-y-3">
          <p className="text-sm text-muted-foreground" data-testid="sso-reauth-no-factors">
            {m['reauth.sso_no_factors']()}
          </p>
          {onCancel && (
            <Button
              type="button"
              variant="outline"
              className="w-full"
              data-testid="sso-reauth-cancel-button"
              onClick={onCancel}
            >
              {m['common.cancel']()}
            </Button>
          )}
        </div>
      )}

      {reauth.phase === 'begin-error' && (
        <div className="space-y-3">
          <p className="text-sm text-muted-foreground" data-testid="sso-reauth-begin-error">
            {m['reauth.sso_begin_error']()}
          </p>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="sso-reauth-retry-button"
            onClick={() => reauth.begin()}
            disabled={reauth.beginPending}
          >
            {m['common.retry']()}
          </Button>
        </div>
      )}

      {reauth.phase === 'ready' && (
        <div className="space-y-4">
          <ReauthFactorForm
            reauth={reauth}
            testIdPrefix="sso-reauth"
            labels={{
              factors: PHONE_FACTOR_LABELS,
              passwordInput: m['reauth.password_label'],
              totpInput: m['profile.phone_factor_totp'],
            }}
            verifyButton={{
              idle: m['reauth.sso_verify_button'],
              pending: m['reauth.sso_verifying'],
              className: 'w-full',
            }}
            passkeyClassName="w-full"
            disabled={isPending}
          />

          {onCancel && (
            <Button
              type="button"
              variant="ghost"
              className="w-full"
              data-testid="sso-reauth-cancel-button"
              onClick={onCancel}
              disabled={reauth.verifyPending || isPending}
            >
              {m['common.cancel']()}
            </Button>
          )}
        </div>
      )}
    </div>
  )
}

export interface SsoReauthDialogProps {
  open: boolean
  targetTitle: string
  targetDescription: string
  onVerified: (reauthToken: string) => void
  /** Mask click-away and cancel: the source product session stays intact. */
  onCancel: () => void
  externalError?: string | null
  isPending?: boolean
}

export function SsoReauthDialog({
  open,
  targetTitle,
  targetDescription,
  onVerified,
  onCancel,
  externalError,
  isPending,
}: SsoReauthDialogProps) {
  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) onCancel()
      }}
    >
      <DialogContent className="sm:max-w-md" data-testid="sso-reauth-dialog">
        <DialogHeader>
          <DialogTitle data-testid="sso-reauth-dialog-title">{targetTitle}</DialogTitle>
          <DialogDescription data-testid="sso-reauth-dialog-description">
            {targetDescription}
          </DialogDescription>
        </DialogHeader>
        <SsoReauthPanel
          onVerified={onVerified}
          onCancel={onCancel}
          externalError={externalError}
          isPending={isPending}
        />
      </DialogContent>
    </Dialog>
  )
}
