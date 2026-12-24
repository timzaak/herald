import { useState } from 'react'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { withTimeout } from '@/lib/totp-utils'
import {
  isWebAuthnSupported,
  prepareCreationOptions,
  serializeAttestation,
} from '@/lib/passkey-utils'
import {
  handleBeginPasskeyRegistration,
  handleFinishPasskeyRegistration,
} from '@/lib/api-generated'
import { obtainReauthToken } from '@/lib/reauth-flow'
import type { BeginRegistrationResponse } from '@/lib/api-generated'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { queryKeys } from '@/data/query-options'
import { z } from 'zod'
import { m } from '@/paraglide/messages'

interface PasskeyRegisterFormProps {
  onSuccess: () => void
  onCancel: () => void
}

type RegisterStep = 'confirm' | 'name'

const step1Schema = z.object({
  password: z.string().min(1, m['profile.passkey_register_password_required']()),
})

const step2Schema = z.object({
  nickname: z.string().min(1).max(128),
})

export function PasskeyRegisterForm({ onSuccess, onCancel }: PasskeyRegisterFormProps) {
  const webAuthnSupported = isWebAuthnSupported()
  const [step, setStep] = useState<RegisterStep>('confirm')
  const [regToken, setRegToken] = useState<string>('')
  const [attestation, setAttestation] = useState<unknown>(null)
  // Password carried to the name step so finish obtains its OWN single-use ticket:
  // the backend consumes one ticket on BOTH begin and finish (design §4.2.2).
  const [password, setPassword] = useState<string>('')

  const beginMutation = useFormMutation({
    mutationFn: async (data: { password: string }) => {
      // Single-use reauth ticket from the user's password, then begin registration with it.
      const token = await obtainReauthToken('bind_authenticator', data.password)
      const response = await withTimeout(
        handleBeginPasskeyRegistration({ body: { reauthToken: token } })
      )
      if (response.error) {
        // Never surface backend details (401 bad password, 422, 409, ...).
        throw new Error(m['profile.passkey_register_failed']())
      }
      return response.data as BeginRegistrationResponse
    },
    // No success toast yet: the credential prompt is silent; finish shows the real one.
    getSuccessMessage: () => '',
    onSuccess: async (data) => {
      try {
        const credential = await navigator.credentials.create(prepareCreationOptions(data.options))
        if (!credential) {
          return
        }
        setRegToken(data.regToken)
        setAttestation(serializeAttestation(credential as PublicKeyCredential))
        setStep('name')
      } catch {
        // User cancelled the browser prompt; swallow silently per US-PK-004.
      }
    },
  })

  const finishMutation = useFormMutation({
    mutationFn: async (data: { regToken: string; attestation: unknown }) => {
      const token = await obtainReauthToken('bind_authenticator', password)
      const response = await withTimeout(
        handleFinishPasskeyRegistration({
          body: { regToken: data.regToken, attestation: data.attestation, reauthToken: token },
        })
      )
      if (response.error) {
        throw new Error(m['profile.passkey_register_failed']())
      }
      return response.data
    },
    getSuccessMessage: () => m['profile.passkey_register_success'](),
    invalidateQueries: [queryKeys.passkeyList()],
    onSuccess: () => {
      onSuccess()
    },
  })

  const confirmForm = useAppForm({
    schema: step1Schema,
    defaultValues: { password: '' },
    onSubmit: async ({ value }) => {
      setPassword(value.password)
      void beginMutation.mutate(value)
    },
  })

  const nameForm = useAppForm({
    schema: step2Schema,
    defaultValues: { nickname: '' },
    onSubmit: async () => {
      void finishMutation.mutate({ regToken, attestation })
    },
  })

  if (!webAuthnSupported) {
    return (
      <div className="space-y-4" data-testid="passkey-register-form">
        <h2 className="text-base font-semibold">{m['profile.passkey_register_title']()}</h2>
        <p className="text-sm text-muted-foreground" data-testid="passkey-unsupported-message">
          {m['profile.passkey_unsupported']()}
        </p>
        <Button type="button" variant="outline" onClick={onCancel}>
          {m['profile.passkey_register_cancel']()}
        </Button>
      </div>
    )
  }

  if (step === 'confirm') {
    return (
      <div className="space-y-4" data-testid="passkey-register-form">
        <h2 className="text-base font-semibold">{m['profile.passkey_register_title']()}</h2>
        <p className="text-muted-foreground">{m['profile.passkey_register_description']()}</p>

        <AppForm>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              e.stopPropagation()
              confirmForm.handleSubmit()
            }}
            className="space-y-4"
          >
            <confirmForm.Field name="password">
              {(field) => (
                <div className="space-y-2">
                  <Label htmlFor="passkey-password">
                    {m['profile.passkey_register_password_label']()}
                  </Label>
                  <PasswordInput
                    id="passkey-password"
                    value={field.state.value ?? ''}
                    onChange={(e) => field.handleChange(e.target.value)}
                    data-testid="passkey-register-password-input"
                  />
                  {(field.state.meta.isTouched || confirmForm.state.isSubmitted) &&
                    field.state.meta.errors.length > 0 && (
                      <p className="text-sm text-destructive">
                        {getFieldErrorMessage(field.state.meta)}
                      </p>
                    )}
                </div>
              )}
            </confirmForm.Field>

            <div className="flex space-x-2">
              <Button
                type="button"
                variant="outline"
                onClick={onCancel}
                data-testid="passkey-register-cancel-button"
              >
                {m['profile.passkey_register_cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={beginMutation.isSubmitting}
                data-testid="passkey-register-submit-button"
              >
                {beginMutation.isSubmitting
                  ? m['profile.passkey_register_registering']()
                  : m['profile.passkey_register_submit']()}
              </Button>
            </div>
          </form>
        </AppForm>
      </div>
    )
  }

  return (
    <div className="space-y-4" data-testid="passkey-register-form">
      <h2 className="text-base font-semibold">{m['profile.passkey_register_step2']()}</h2>
      <p className="text-muted-foreground">{m['profile.passkey_register_description']()}</p>

      <AppForm>
        <form
          onSubmit={(e) => {
            e.preventDefault()
            e.stopPropagation()
            nameForm.handleSubmit()
          }}
          className="space-y-4"
        >
          <nameForm.Field name="nickname">
            {(field) => (
              <div className="space-y-2">
                <Label htmlFor="passkey-nickname">
                  {m['profile.passkey_register_nickname_label']()}
                </Label>
                <Input
                  id="passkey-nickname"
                  type="text"
                  value={field.state.value ?? ''}
                  onChange={(e) => field.handleChange(e.target.value)}
                  placeholder={m['profile.passkey_register_nickname_placeholder']()}
                  data-testid="passkey-rename-input"
                  autoFocus
                />
                {(field.state.meta.isTouched || nameForm.state.isSubmitted) &&
                  field.state.meta.errors.length > 0 && (
                    <p className="text-sm text-destructive">
                      {getFieldErrorMessage(field.state.meta)}
                    </p>
                  )}
              </div>
            )}
          </nameForm.Field>

          <div className="flex space-x-2">
            <Button
              type="button"
              variant="outline"
              onClick={onCancel}
              data-testid="passkey-register-cancel-button"
            >
              {m['profile.passkey_register_cancel']()}
            </Button>
            <Button
              type="submit"
              disabled={finishMutation.isSubmitting}
              data-testid="passkey-register-submit-button"
            >
              {finishMutation.isSubmitting
                ? m['profile.passkey_register_finishing']()
                : m['profile.passkey_register_finish']()}
            </Button>
          </div>
        </form>
      </AppForm>
    </div>
  )
}
