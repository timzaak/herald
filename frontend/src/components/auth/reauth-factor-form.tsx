import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import type { ReauthFactor } from '@/lib/api-generated'
import { CODE_LENGTH, type ReauthFactors } from './use-reauth-factors'

// Stateless render of the use-reauth-factors state: each surface keeps its
// own copy, testids, and button styling.

export interface ReauthFactorFormProps {
  reauth: ReauthFactors
  testIdPrefix: string
  labels: {
    factors: Record<ReauthFactor, () => string>
    passwordInput: () => string
    totpInput: () => string
  }
  verifyButton: {
    idle: () => string
    pending: () => string
    variant?: 'default' | 'destructive'
    className?: string
    /** Pending state via the Button loading spinner instead of the label swap. */
    spinner?: boolean
  }
  passkeyClassName?: string
  disabled?: boolean
}

export function ReauthFactorForm({
  reauth,
  testIdPrefix,
  labels,
  verifyButton,
  passkeyClassName,
  disabled = false,
}: ReauthFactorFormProps) {
  const {
    factors,
    selectedFactor,
    credential,
    setCredential,
    selectFactor,
    submit,
    verifyPending,
  } = reauth

  return (
    <>
      {factors.length > 1 && (
        <RadioGroup value={selectedFactor} onValueChange={selectFactor} className="gap-2">
          {factors.map((factor) => (
            <div key={factor} className="flex items-center gap-2">
              <RadioGroupItem
                value={factor}
                id={`${testIdPrefix}-factor-${factor}`}
                data-testid={`${testIdPrefix}-factor-${factor}-radio`}
              />
              <Label htmlFor={`${testIdPrefix}-factor-${factor}`}>{labels.factors[factor]()}</Label>
            </div>
          ))}
        </RadioGroup>
      )}

      {selectedFactor === 'password' && (
        <div className="space-y-2">
          <Label htmlFor={`${testIdPrefix}-password-input`}>{labels.passwordInput()}</Label>
          <PasswordInput
            id={`${testIdPrefix}-password-input`}
            autoComplete="current-password"
            value={credential}
            onChange={(e) => setCredential(e.target.value)}
            data-testid={`${testIdPrefix}-password-input`}
          />
        </div>
      )}

      {selectedFactor === 'totp' && (
        <div className="space-y-2">
          <Label htmlFor={`${testIdPrefix}-totp-input`}>{labels.totpInput()}</Label>
          <Input
            id={`${testIdPrefix}-totp-input`}
            inputMode="numeric"
            maxLength={CODE_LENGTH}
            autoComplete="one-time-code"
            value={credential}
            onChange={(e) => setCredential(e.target.value)}
            data-testid={`${testIdPrefix}-totp-input`}
          />
        </div>
      )}

      {selectedFactor === 'passkey' ? (
        <Button
          type="button"
          variant="outline"
          className={passkeyClassName}
          data-testid={`${testIdPrefix}-passkey-button`}
          onClick={() => void submit()}
          disabled={verifyPending || disabled}
        >
          {labels.factors.passkey()}
        </Button>
      ) : (
        <Button
          type="button"
          variant={verifyButton.variant}
          className={verifyButton.className}
          data-testid={`${testIdPrefix}-verify-button`}
          onClick={submit}
          disabled={verifyPending || disabled}
          loading={verifyButton.spinner ? verifyPending : undefined}
        >
          {verifyPending ? verifyButton.pending() : verifyButton.idle()}
        </Button>
      )}
    </>
  )
}
