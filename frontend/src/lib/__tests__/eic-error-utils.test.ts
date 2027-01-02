import { it, expect } from 'vitest'
import { eicMessage, eicStatus } from '../eic-error-utils'
it.each([
  'EIC_ASSIGNMENT_REQUIRED',
  'EIC_BUILTIN_CLIENT_IMMUTABLE',
  'EIC_GROUP_NAME_CONFLICT',
  'EIC_MFA_ENROLLMENT_REQUIRED',
  'EIC_MFA_STEP_UP_REQUIRED',
  'EIC_PROVISIONING_BLOCKED',
  'EIC_PROVISIONING_PENDING',
  'EIC_RESTORE_CONFIRMATION_REQUIRED',
  'EIC_REVOCATION_PENDING',
  'EIC_SAML_ACS_MISMATCH',
  'EIC_SAML_CERT_ROTATION_INVALID_STATE',
  'EIC_SAML_FRESH_LOGIN_REQUIRED',
  'EIC_SAML_REQUEST_EXPIRED',
  'EIC_SAML_REQUEST_REPLAYED',
  'EIC_SAML_REQUEST_UNSIGNED',
  'EIC_SAML_SIGNATURE_INVALID',
  'EIC_SAML_SP_ENTITY_CONFLICT',
  'EIC_SAML_SP_INVALID_ACS_URL',
  'EIC_SAML_SP_INVALID_CERTIFICATE',
  'EIC_SAML_SP_UNTRUSTED',
  'EIC_SAML_TRANSACTION_CONSUMED_OR_EXPIRED',
  'EIC_SCIM_CONFLICT_STATE_INVALID',
  'EIC_SCIM_INVALID_ENDPOINT',
  'EIC_SCIM_REMOTE_ALREADY_LINKED',
  'EIC_SCIM_TOKEN_REQUIRED',
  'EIC_USER_DISABLED',
  'EIC_USER_NOT_DISABLED',
])('maps %s to user-facing recovery copy', (code) => {
  expect(eicMessage(code)).toBeTruthy()
  expect(eicMessage(code)).not.toContain('EIC_')
})
it('leaves unrelated errors to the normal API error handler', () =>
  expect(eicMessage('toString')).toBeUndefined())
it.each(['pending', 'in_progress', 'paused_conflict', 'failed_permanent', 'superseded'])(
  'labels SCIM task state %s instead of leaking the raw enum',
  (state) => {
    expect(eicStatus(state)).toBeTruthy()
    expect(eicStatus(state)).not.toBe(state)
  }
)
