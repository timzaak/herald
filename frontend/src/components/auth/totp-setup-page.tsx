import { useState, useRef, useCallback } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useNavigate } from '@tanstack/react-router'
import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'
import { QRCodeCanvas } from 'qrcode.react'
import { Button } from '@/components/ui/button'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { Checkbox } from '@/components/ui/checkbox'
import { BackupCodesDisplay } from '@/components/profile/totp/backup-codes-display'
import { handleEnableTotp, handleVerifyTotpSetup } from '@/lib/api-generated'
import { obtainReauthToken } from '@/lib/reauth-flow'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { withTimeout, type TotpData } from '@/lib/totp-utils'
import { QUERY_KEYS } from '@/lib/constants'
import { z } from 'zod'
import { Loader2, ArrowLeft } from 'lucide-react'
import type { EnableTotpResponse, VerifyTotpSetupResponse } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'

type SetupStep = 'password' | 'qr-code' | 'verify'

const STEP_NUMBER: Record<SetupStep, number> = {
  password: 1,
  'qr-code': 2,
  verify: 3,
}

const passwordSchema = z.object({
  password: z.string().min(1, m['profile.totp_password_required']()),
})

export function TotpSetupPage() {
  const navigate = useNavigate()
  const realmContext = useResolvedRealmContext()
  const queryClient = useQueryClient()

  const [step, setStep] = useState<SetupStep>('password')
  const [setupData, setSetupData] = useState<TotpData | null>(null)
  const [savedBackupCodes, setSavedBackupCodes] = useState(false)
  const [verificationCode, setVerificationCode] = useState('')

  const generateMutation = useFormMutation<EnableTotpResponse, { password: string }>({
    mutationFn: async (data) => {
      // Bind-authenticator reauth: single-use ticket from the password, then enable with it.
      const reauth_token = await obtainReauthToken('bind_authenticator', data.password)
      const response = await withTimeout(handleEnableTotp({ body: { ...data, reauth_token } }))
      if (response.error) {
        throw response.error
      }
      return response.data as EnableTotpResponse
    },
    getSuccessMessage: () => m['profile.totp_setup_generated_success'](),
    onSuccess: (data) => {
      setSetupData({
        secret: data.secret,
        qrCodeUrl: data.qrCodeUrl,
        backupCodes: data.backupCodes,
        tempToken: data.tempToken,
      })
      setStep('qr-code')
    },
  })

  const passwordForm = useAppForm({
    schema: passwordSchema,
    defaultValues: { password: '' },
    onSubmit: async ({ value }) => {
      void generateMutation.mutate(value)
    },
  })

  const verifyMutation = useFormMutation<
    VerifyTotpSetupResponse,
    { code: string; tempToken: string }
  >({
    mutationFn: async (data) => {
      const response = await withTimeout(handleVerifyTotpSetup({ body: data }))
      if (response.error) {
        throw response.error
      }
      return response.data as VerifyTotpSetupResponse
    },
    invalidateQueries: [[QUERY_KEYS.TOTP_STATUS]],
    getSuccessMessage: () => m['profile.totp_setup_enabled_success'](),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: [QUERY_KEYS.TOTP_STATUS] })
      navigate({ to: realmPath(realmContext, '/user/security') })
    },
  })

  const handleCheckboxChange = useCallback((checked: boolean | string) => {
    setSavedBackupCodes(checked === true)
  }, [])

  const isVerifyDisabled =
    verificationCode.length !== 6 || !savedBackupCodes || verifyMutation.isSubmitting

  const currentStepNumber = STEP_NUMBER[step]

  return (
    <div
      className="container max-w-2xl mx-auto py-6 px-0 space-y-6 md:px-6"
      data-testid="totp-setup-page"
    >
      <div className="flex items-center gap-4">
        <Button
          variant="ghost"
          size="icon"
          onClick={() => navigate({ to: realmPath(realmContext, '/user/security') })}
          data-testid="totp-setup-back-to-security"
          aria-label={m['profile.totp_setup_back_to_security']()}
        >
          <ArrowLeft className="h-5 w-5" />
        </Button>
        <div className="flex-1">
          <h1 className="text-xl font-semibold tracking-tight" data-testid="totp-setup-page-title">
            {m['profile.totp_setup_title']()}
          </h1>
          <p
            className="text-sm text-muted-foreground mt-1"
            data-testid="totp-setup-page-description"
          >
            {m['profile.totp_setup_step_of']({ step: currentStepNumber })}
          </p>
        </div>
      </div>

      <div
        className="flex gap-2"
        role="progressbar"
        aria-valuenow={currentStepNumber}
        aria-valuemin={1}
        aria-valuemax={3}
        data-testid="totp-setup-step-indicator"
      >
        {[1, 2, 3].map((s) => (
          <div
            key={s}
            className={`h-1.5 flex-1 rounded-full transition-colors ${
              s <= currentStepNumber ? 'bg-primary' : 'bg-muted'
            }`}
          />
        ))}
      </div>

      <div role="region" aria-live="polite" aria-atomic="true">
        {step === 'password' && (
          <div
            className="space-y-4 animate-in fade-in slide-in-from-bottom-2 duration-200"
            data-testid="totp-setup-step-password"
            role="group"
            aria-labelledby="totp-password-heading"
          >
            <p id="totp-password-heading" className="text-sm text-muted-foreground">
              {m['profile.totp_setup_password_heading']()}
            </p>
            <AppForm>
              <form
                onSubmit={(e) => {
                  e.preventDefault()
                  e.stopPropagation()
                  passwordForm.handleSubmit()
                }}
                className="space-y-4"
              >
                <passwordForm.Field name="password">
                  {(field) => (
                    <div className="space-y-2">
                      <Label htmlFor="totp-password">
                        {m['profile.totp_setup_password_label']()}
                      </Label>
                      <PasswordInput
                        id="totp-password"
                        value={field.state.value ?? ''}
                        onChange={(e) => field.handleChange(e.target.value)}
                        data-testid="totp-setup-password-input"
                        autoFocus
                        aria-describedby="totp-password-hint"
                        aria-invalid={field.state.meta.errors.length > 0}
                        aria-required="true"
                      />
                      <p id="totp-password-hint" className="text-xs text-muted-foreground">
                        {m['profile.totp_setup_password_hint']()}
                      </p>
                      {(field.state.meta.isTouched || passwordForm.state.isSubmitted) &&
                        field.state.meta.errors.length > 0 && (
                          <p
                            className="text-sm text-destructive"
                            data-testid="totp-password-error"
                            role="alert"
                          >
                            {getFieldErrorMessage(field.state.meta)}
                          </p>
                        )}
                    </div>
                  )}
                </passwordForm.Field>
              </form>
            </AppForm>
          </div>
        )}

        {step === 'qr-code' && setupData && (
          <div
            className="space-y-6 animate-in fade-in slide-in-from-bottom-2 duration-200"
            data-testid="totp-setup-step-qr-code"
            role="group"
            aria-labelledby="totp-qr-heading"
          >
            <p id="totp-qr-heading" className="text-sm text-muted-foreground">
              {m['profile.totp_setup_qr_heading']()}
            </p>

            <div className="flex justify-center">
              <div
                className="inline-flex items-center justify-center p-4 bg-white rounded-xl border-2 border-border shadow-sm"
                data-testid="totp-qr-code-container"
                data-secret={setupData.secret}
                role="img"
                aria-label={m['profile.totp_setup_qr_alt']()}
              >
                <QRCodeCanvas
                  value={setupData.qrCodeUrl}
                  size={200}
                  level="M"
                  data-testid="totp-qr-code"
                />
              </div>
            </div>

            <BackupCodesDisplay backupCodes={setupData.backupCodes} />

            <div className="flex items-center space-x-2">
              <Checkbox
                id="saved-backup-codes"
                checked={savedBackupCodes}
                onCheckedChange={handleCheckboxChange}
                data-testid="totp-saved-backup-codes-checkbox"
                aria-required="true"
                aria-describedby="saved-backup-codes-label"
              />
              <Label
                htmlFor="saved-backup-codes"
                data-testid="totp-saved-backup-codes-label"
                id="saved-backup-codes-label"
              >
                {m['profile.totp_setup_saved_codes_label']()}
              </Label>
            </div>
          </div>
        )}

        {step === 'verify' && (
          <div
            className="space-y-6 animate-in fade-in slide-in-from-bottom-2 duration-200"
            data-testid="totp-setup-step-verify"
            role="group"
            aria-labelledby="totp-verify-heading"
          >
            <p id="totp-verify-heading" className="text-sm text-muted-foreground">
              {m['profile.totp_setup_verify_heading']()}
            </p>

            <div className="space-y-2">
              <Label htmlFor="totp-verification-code">
                {m['profile.verification_code_label']()}
              </Label>
              <OtpCodeInput
                value={verificationCode}
                onChange={setVerificationCode}
                disabled={verifyMutation.isSubmitting}
              />
            </div>

            {verifyMutation.isSubmitting && (
              <div
                className="flex items-center gap-2 text-sm text-muted-foreground"
                data-testid="totp-verify-loading"
                role="status"
                aria-live="polite"
              >
                <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
                {m['profile.totp_setup_verifying_code']()}
              </div>
            )}
          </div>
        )}
      </div>

      <div
        className="flex flex-wrap justify-between gap-2 pt-4"
        role="navigation"
        aria-label={m['profile.totp_setup_nav_aria']()}
      >
        {step === 'password' && (
          <>
            <div />
            <Button
              onClick={() => passwordForm.handleSubmit()}
              disabled={generateMutation.isSubmitting}
              data-testid="totp-setup-generate-button"
              aria-label={m['profile.totp_setup_generate_aria']()}
            >
              {generateMutation.isSubmitting ? (
                <>
                  <Loader2 className="h-4 w-4 mr-2 animate-spin" aria-hidden="true" />
                  {m['profile.totp_setup_generating']()}
                </>
              ) : (
                m['profile.totp_setup_generate']()
              )}
            </Button>
          </>
        )}

        {step === 'qr-code' && (
          <>
            <Button
              variant="outline"
              onClick={() => {
                setStep('password')
                setSetupData(null)
                setSavedBackupCodes(false)
              }}
              data-testid="totp-setup-back-button"
              aria-label={m['profile.totp_setup_back_to_password_aria']()}
            >
              {m['common.back']()}
            </Button>
            <Button
              onClick={() => setStep('verify')}
              disabled={!savedBackupCodes}
              data-testid="totp-setup-next-button"
              aria-label={m['profile.totp_setup_next_aria']()}
            >
              {m['profile.totp_setup_next']()}
            </Button>
          </>
        )}

        {step === 'verify' && (
          <>
            <Button
              variant="outline"
              onClick={() => setStep('qr-code')}
              data-testid="totp-verify-back-button"
              aria-label={m['profile.totp_setup_back_to_qr_aria']()}
            >
              {m['common.back']()}
            </Button>
            <Button
              onClick={() => {
                if (setupData) {
                  verifyMutation.mutate({
                    code: verificationCode,
                    tempToken: setupData.tempToken,
                  })
                }
              }}
              disabled={isVerifyDisabled}
              data-testid="totp-verify-submit-button"
              aria-label={m['profile.totp_setup_verify_aria']()}
            >
              {verifyMutation.isSubmitting ? (
                <>
                  <Loader2 className="h-4 w-4 mr-2 animate-spin" aria-hidden="true" />
                  {m['profile.totp_verifying']()}
                </>
              ) : (
                m['profile.totp_setup_verify_enable']()
              )}
            </Button>
          </>
        )}
      </div>
    </div>
  )
}

function OtpCodeInput({
  value,
  onChange,
  disabled = false,
}: {
  value: string
  onChange: (value: string) => void
  disabled?: boolean
}) {
  const inputRefs = useRef<(HTMLInputElement | null)[]>([])
  const length = 6

  const handleChange = useCallback(
    (index: number, char: string) => {
      const digit = char.replace(/\D/g, '').slice(0, 1)
      if (char && !digit) return

      const newCode = value.padEnd(length, ' ').split('')
      newCode[index] = digit
      const nextValue = newCode.join('').replace(/ /g, '')
      onChange(nextValue)

      if (digit && index < length - 1) {
        inputRefs.current[index + 1]?.focus()
      }
    },
    [value, onChange, length]
  )

  const handleKeyDown = useCallback(
    (index: number, e: React.KeyboardEvent<HTMLInputElement>) => {
      if (e.key === 'Backspace') {
        if (!value[index] && index > 0) {
          const newCode = value.padEnd(length, ' ').split('')
          newCode[index - 1] = ''
          onChange(newCode.join('').replace(/ /g, ''))
          inputRefs.current[index - 1]?.focus()
        } else {
          const newCode = value.padEnd(length, ' ').split('')
          newCode[index] = ''
          onChange(newCode.join('').replace(/ /g, ''))
        }
      } else if (e.key === 'ArrowLeft' && index > 0) {
        inputRefs.current[index - 1]?.focus()
      } else if (e.key === 'ArrowRight' && index < length - 1) {
        inputRefs.current[index + 1]?.focus()
      }
    },
    [value, onChange, length]
  )

  const handlePaste = useCallback(
    (e: React.ClipboardEvent) => {
      e.preventDefault()
      const pasted = e.clipboardData.getData('text').replace(/\D/g, '').slice(0, length)
      if (pasted) {
        onChange(pasted)
        const focusIndex = Math.min(pasted.length, length - 1)
        inputRefs.current[focusIndex]?.focus()
      }
    },
    [onChange, length]
  )

  return (
    <div className="flex gap-2 justify-center" data-testid="totp-otp-input">
      {Array.from({ length }, (_, index) => (
        <input
          key={index}
          ref={(el) => {
            inputRefs.current[index] = el
          }}
          type="text"
          inputMode="numeric"
          maxLength={1}
          value={value[index] ?? ''}
          onChange={(e) => handleChange(index, e.target.value)}
          onKeyDown={(e) => handleKeyDown(index, e)}
          onPaste={handlePaste}
          disabled={disabled}
          data-testid={`totp-otp-digit-${index}`}
          className="w-10 h-12 text-center text-xl font-semibold border-2 border-input rounded-lg
            focus:border-primary focus:ring-2 focus:ring-primary/20 focus:outline-none
            transition-all disabled:cursor-not-allowed disabled:border-transparent disabled:bg-muted disabled:text-muted-foreground
            md:w-12 md:h-14 md:text-2xl"
          aria-label={m['profile.totp_setup_digit_aria']({ digit: index + 1 })}
        />
      ))}
    </div>
  )
}
