import { useState } from 'react'
import { createFileRoute } from '@tanstack/react-router'
import { useMutation, useQuery } from '@tanstack/react-query'
import { z } from 'zod'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { TextField } from '@/components/shared/form-fields/text-field'
import { changeEmailRequest } from '@/lib/api-generated'
import { publicConfigQueryOptions } from '@/data/query-options'
import { resolveApiError } from '@/lib/error-utils'
import { logoutFlow } from '@/lib/auth-utils'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { isPlaceholderEmail } from '@/lib/placeholder-email'
import { emailSchema } from '@/lib/schemas/common'
import { useAuthStore } from '@/stores/auth-store'
import { PageHeader } from '@/components/shared'
import { m } from '@/paraglide/messages'

export const Route = createFileRoute('/$realmId/user/bind-email')({
  component: BindEmailPage,
})

type BindStep = 'form' | 'sent' | 'session-stale'

/**
 * First-mailbox binding for placeholder-email accounts (third-party sign-ins
 * that returned no address). The root guard makes this page the only
 * destination for such users, so it owns the full flow: the send skips the
 * reauth step (those accounts own no second factor — the backend instead
 * requires the login session itself to be fresh) and a stale session routes
 * to re-login instead of a dead end.
 */
export function BindEmailPage() {
  const realmId = useResolvedRealmId()
  const currentEmail = useAuthStore((state) => state.user?.email ?? null)
  const {
    data: publicConfig,
    isLoading: configLoading,
    isError: configError,
  } = useQuery(publicConfigQueryOptions(realmId))
  // Without a usable email channel the confirmation mail can never be sent —
  // surface a contact-the-admin dead end (with logout) instead of a form that
  // would 400 on submit. On a failed config probe the form still renders; the
  // backend 400 gate is the final guard (same stance as the profile page).
  const configKnown = !configLoading && !configError && publicConfig !== undefined
  const emailConfigured = publicConfig?.emailChannelConfigured === true

  const [step, setStep] = useState<BindStep>('form')
  const [error, setError] = useState<string | null>(null)
  const [sentTo, setSentTo] = useState('')

  const requestMutation = useMutation({
    mutationFn: (newEmail: string) => changeEmailRequest({ path: { realmId }, body: { newEmail } }),
    onSuccess: (response, newEmail) => {
      if (response.error) {
        const resolved = resolveApiError(response.error)
        // The freshness window (login within the last 15 minutes) closed.
        // Signing in again via the provider mints a fresh session, so route
        // to logout → login rather than offering a retry that cannot pass.
        if (resolved.code === 'session_stale' || resolved.status === 401) {
          setStep('session-stale')
          return
        }
        // Map like change-email-dialog's requestFailureMessage: only the
        // backend's 400 mail-channel gate is a configuration problem —
        // transient SMTP/DB failures (5xx) and cross-realm tokens (403) must
        // not masquerade as one.
        setError(
          resolved.status === 429
            ? m['profile.change_email_error_rate_limited']()
            : resolved.status === 400
              ? m['profile.bind_email_error_not_configured']()
              : m['profile.change_email_error_send_failed']()
        )
        return
      }
      setSentTo(newEmail)
      setError(null)
      setStep('sent')
    },
    onError: () => setError(m['profile.change_email_error_send_failed']()),
  })

  return (
    <div className="space-y-8">
      <PageHeader title={m['profile.bind_email_page_title']()} headingTestId="bind-email-title" />

      <section className="max-w-lg space-y-4" data-testid="bind-email-card">
        <p className="text-sm text-muted-foreground">{m['profile.bind_email_description']()}</p>

        {currentEmail && (
          <p className="text-sm text-muted-foreground" data-testid="bind-email-current">
            {m['profile.bind_email_current_label']()}: {currentEmail}
          </p>
        )}

        {configLoading && (
          <p className="text-sm text-muted-foreground" data-testid="bind-email-config-loading">
            {m['profile.loading']()}
          </p>
        )}

        {configKnown && !emailConfigured && (
          <div className="space-y-4" data-testid="bind-email-unconfigured">
            <p className="text-sm text-destructive">
              {m['profile.bind_email_error_not_configured']()}
            </p>
          </div>
        )}

        {step === 'form' && (!configKnown || emailConfigured) && (
          <BindEmailForm
            currentEmail={currentEmail}
            submitting={requestMutation.isPending}
            onSubmitEmail={(newEmail) => {
              setError(null)
              requestMutation.mutate(newEmail)
            }}
          />
        )}

        {step === 'sent' && (
          <div className="space-y-4" data-testid="bind-email-sent-panel">
            <p className="text-sm">{m['profile.change_email_sent_notice']({ email: sentTo })}</p>
            <p className="text-sm text-muted-foreground">
              {m['profile.bind_email_sent_next_note']()}
            </p>
            <div>
              <Button
                type="button"
                variant="outline"
                data-testid="bind-email-resend-button"
                onClick={() => {
                  setError(null)
                  requestMutation.mutate(sentTo)
                }}
                disabled={requestMutation.isPending}
              >
                {m['profile.change_email_resend_button']()}
              </Button>
            </div>
          </div>
        )}

        {step === 'session-stale' && (
          <div className="space-y-4" data-testid="bind-email-session-stale">
            <p className="text-sm text-destructive">
              {m['profile.bind_email_error_session_stale']()}
            </p>
            <Button
              type="button"
              data-testid="bind-email-relogin-button"
              onClick={() => void logoutFlow(realmId)}
            >
              {m['profile.bind_email_relogin_button']()}
            </Button>
          </div>
        )}

        {error && (
          <Alert variant="destructive">
            <AlertDescription data-testid="bind-email-error-message">{error}</AlertDescription>
          </Alert>
        )}

        {step !== 'session-stale' && <LogoutButton realmId={realmId} />}
      </section>
    </div>
  )
}

/** Escape hatch: the page is non-skippable, but leaving must always be possible. */
function LogoutButton({ realmId }: { realmId: string }) {
  return (
    <div>
      <Button
        type="button"
        variant="outline"
        size="sm"
        data-testid="bind-email-logout-button"
        onClick={() => void logoutFlow(realmId)}
      >
        {m['user_menu.logout']()}
      </Button>
    </div>
  )
}

function BindEmailForm({
  currentEmail,
  submitting,
  onSubmitEmail,
}: {
  currentEmail: string | null
  submitting: boolean
  onSubmitEmail: (newEmail: string) => void
}) {
  const form = useAppForm({
    schema: z.object({
      newEmail: emailSchema
        .refine((value) => !isPlaceholderEmail(value), {
          error: () => m['profile.bind_email_error_placeholder_target'](),
        })
        .refine(
          (value) =>
            !currentEmail || value.trim().toLowerCase() !== currentEmail.trim().toLowerCase(),
          { error: () => m['profile.change_email_error_same_email']() }
        ),
    }),
    defaultValues: { newEmail: '' },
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
          dataTestId="bind-email-new-email-input"
        />
        <Button
          type="submit"
          data-testid="bind-email-submit-button"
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
