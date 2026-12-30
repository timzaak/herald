import { resolveApiError } from './error-utils'
import { m } from '@/paraglide/messages'
import { PERMISSION } from './constants/auth-constants'

export function enterprisePermissions(enabled: boolean, permissions?: string[]) {
  const grants = new Set(permissions?.map((p) => p.replace(':', '.')))
  const view = enabled && grants.has(PERMISSION.SETTINGS_VIEW) && grants.has(PERMISSION.ORGS_VIEW)
  return {
    view,
    manage: view && grants.has(PERMISSION.SETTINGS_MANAGE) && grants.has(PERMISSION.ORGS_MANAGE),
  }
}

const messages = new Map<string, () => string>([
  ['Second factor required', () => m['login.enterprise.mfaRequired']()],
  ['enterprise_identity_disabled', () => m['enterprise_identity.enterprise_identity_disabled']()],
  ['no_login_method_available', () => m['enterprise_identity.no_login_method_available']()],
  ['login_method_conflict', () => m['enterprise_identity.login_method_conflict']()],
  ['org_admin_protection_violated', () => m['enterprise_identity.org_admin_protection_violated']()],
  ['enterprise_org_access_denied', () => m['enterprise_identity.enterprise_org_access_denied']()],
  ['scim_user_not_provisioned', () => m['enterprise_identity.scim_user_not_provisioned']()],
  ['scim_paused', () => m['enterprise_identity.scim_paused']()],
  ['identity_link_conflict', () => m['enterprise_identity.identity_link_conflict']()],
  ['saml_response_invalid', () => m['enterprise_identity.saml_response_invalid']()],
  ['saml_response_replayed', () => m['enterprise_identity.saml_response_replayed']()],
  ['org_ldap_unavailable', () => m['enterprise_identity.org_ldap_unavailable']()],
  ['email_delivery_failed', () => m['enterprise_identity.email_delivery_failed']()],
  ['version_conflict', () => m['enterprise_identity.version_conflict']()],
  ['org_login_unavailable', () => m['enterprise_identity.no_login_method_available']()],
])

// Some API errors carry the domain code in message with a generic HTTP code.
// Only render known translations, never the server's diagnostic text.
export function enterpriseError(error: unknown) {
  const { code, message } = resolveApiError(error)
  return messages.get(code ?? '') ?? messages.get(message?.split(':')[0] ?? '')
}
