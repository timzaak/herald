import { m } from '@/paraglide/messages'
import { resolveApiError, getErrorMessage } from './error-utils'

const messages: Record<string, () => string> = {
  EIC_ASSIGNMENT_REQUIRED: () => m['eic.unassigned'](),
  EIC_PROVISIONING_PENDING: () => m['eic.pending'](),
  EIC_PROVISIONING_BLOCKED: () => m['eic.blocked'](),
  EIC_USER_DISABLED: () => m['eic.disabled'](),
  EIC_MFA_STEP_UP_REQUIRED: () => m['eic.step'](),
  EIC_MFA_ENROLLMENT_REQUIRED: () => m['eic.enroll'](),
  EIC_BUILTIN_CLIENT_IMMUTABLE: () => m['eic.builtin'](),
  EIC_GROUP_NAME_CONFLICT: () => m['eic.duplicate'](),
  EIC_RESTORE_CONFIRMATION_REQUIRED: () => m['eic.changed'](),
  EIC_USER_NOT_DISABLED: () => m['eic.already'](),
  EIC_SAML_SP_INVALID_ACS_URL: () => m['eic.https'](),
  EIC_SAML_SP_INVALID_CERTIFICATE: () => m['eic.pem'](),
  EIC_SAML_SP_ENTITY_CONFLICT: () => m['eic.entityConflict'](),
  EIC_SAML_CERT_ROTATION_INVALID_STATE: () => m['eic.rotationChanged'](),
  EIC_SAML_REQUEST_UNSIGNED: () => m['eic.untrusted'](),
  EIC_SAML_SIGNATURE_INVALID: () => m['eic.untrusted'](),
  EIC_SAML_SP_UNTRUSTED: () => m['eic.untrusted'](),
  EIC_SAML_ACS_MISMATCH: () => m['eic.untrusted'](),
  EIC_SAML_REQUEST_EXPIRED: () => m['eic.restart'](),
  EIC_SAML_REQUEST_REPLAYED: () => m['eic.restart'](),
  EIC_SAML_TRANSACTION_CONSUMED_OR_EXPIRED: () => m['eic.restart'](),
  EIC_SAML_FRESH_LOGIN_REQUIRED: () => m['eic.fresh'](),
  EIC_SCIM_INVALID_ENDPOINT: () => m['eic.https'](),
  EIC_SCIM_TOKEN_REQUIRED: () => m['eic.tokenRequired'](),
  EIC_SCIM_CONFLICT_STATE_INVALID: () => m['eic.reviewChanged'](),
  EIC_SCIM_REMOTE_ALREADY_LINKED: () => m['eic.linked'](),
  EIC_REVOCATION_PENDING: () => m['eic.revocationPending'](),
}
export function eicMessage(code?: string | null) {
  return code && Object.hasOwn(messages, code) ? messages[code]() : undefined
}
export function eicError(error: unknown) {
  return eicMessage(resolveApiError(error).code) ?? getErrorMessage(error)
}

const statuses: Record<string, () => string> = {
  ready: () => m['eic.stReady'](),
  blocked: () => m['eic.stBlocked'](),
  provisioning: () => m['eic.stProvisioning'](),
  reactivating: () => m['eic.stReactivating'](),
  conflict_pending: () => m['eic.stConflict'](),
  conflict_cancelled: () => m['eic.stCancelled'](),
  provision_failed: () => m['eic.stFailed'](),
  reactivate_failed: () => m['eic.stReactFailed'](),
  deactivating: () => m['eic.stDeactivating'](),
  deactivated: () => m['eic.stOff'](),
  deactivate_failed: () => m['eic.stOffFailed'](),
  not_applicable: () => m['eic.stNa'](),
  normal: () => m['eic.stNormal'](),
  forbidden: () => m['eic.stForbidden'](),
  create: () => m['eic.stCreate'](),
  provision: () => m['eic.stProvision'](),
  reactivate: () => m['eic.stReact'](),
  deactivate: () => m['eic.stDeactivate'](),
  pending: () => m['eic.stPending'](),
  running: () => m['eic.stRunning'](),
  failed: () => m['eic.stError'](),
  succeeded: () => m['eic.stDone'](),
  in_progress: () => m['eic.stInProgress'](),
  paused_conflict: () => m['eic.stPausedConflict'](),
  failed_permanent: () => m['eic.stFailedPermanent'](),
  superseded: () => m['eic.stSuperseded'](),
}
export function eicStatus(value?: string | null) {
  return value && Object.hasOwn(statuses, value) ? statuses[value]() : value || '—'
}
