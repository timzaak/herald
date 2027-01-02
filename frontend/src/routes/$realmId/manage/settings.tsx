import { SamlIdpTab } from '@/components/settings/saml-idp-tab'
import { createFileRoute } from '@tanstack/react-router'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import {
  listRealmConfigs,
  batchUpsertRealmConfigs,
  deleteRealmConfig,
  updateRealm,
  handleUpdateRealmPasskeyConfig,
  handleUpdateRealmEmailOtpConfig,
  handleSaveWhiteLabelDraft,
  handlePublishWhiteLabelConfig,
  handleDiscardWhiteLabelDraft,
  handleRestoreWhiteLabelConfig,
  handleUpdateCustomDomainConfig,
  updateRealmPhoneLoginConfig,
} from '@/lib/api-generated'
import type { UpsertRealmConfigRequest } from '@/lib/api-generated/types.gen'
import { TOTPConfigForm as TOTPConfigFormComponent } from '@/components/realm-config/totp-config-form'
import { PasskeyConfigForm as PasskeyConfigFormComponent } from '@/components/realm-config/passkey-config-form'
import { RegistrationConfigForm as RegistrationConfigFormComponent } from '@/components/realm-config/registration-config-form'
import { SingleSwitchConfigForm } from '@/components/realm-config/single-switch-config-form'
import { WelcomeEmailConfigForm as WelcomeEmailConfigFormComponent } from '@/components/realm-config/welcome-email-config-form'
import { EmailConfigForm as EmailConfigFormComponent } from '@/components/realm-config/email-config-form'
import { SmsConfigForm as SmsConfigFormComponent } from '@/components/realm-config/sms-config-form'
import { LdapConfigForm as LdapConfigFormComponent } from '@/components/realm-config/ldap-config-form'
import { WhiteLabelConfigForm as WhiteLabelConfigFormComponent } from '@/components/realm-config/white-label-config-form'
import { CustomDomainConfigForm as CustomDomainConfigFormComponent } from '@/components/realm-config/custom-domain-config-form'
import { ProviderConfigPage } from '@/components/oauth-config/provider-config-page'
import { LegalAgreementTab } from '@/components/settings/LegalAgreementTab'
import { UserAttributesPanel } from '@/components/settings/user-attributes-panel'
import { ExternalMcpResourcesTab } from '@/components/settings/external-mcp-resources-tab'
import { EmailTemplatesPanel } from '@/components/settings/email-templates-panel'
import { SmsRoutingPanel } from '@/components/settings/sms-routing-panel'
import { useAuth } from '@/hooks/use-auth'
import { ADMIN_REALM_ID, PERMISSION } from '@/lib/constants/auth-constants'
import { toast } from 'sonner'
import { TabsContent } from '@/components/ui/tabs'
import { SettingsNavigation } from '@/components/settings/settings-navigation'
import type {
  TOTPConfigForm,
  RegistrationConfigForm,
  PlatformSignupConfigForm,
  WelcomeEmailConfigForm,
  EmailConfigForm,
  SmsConfigForm,
  PhoneLoginConfigForm,
  PasskeyConfigForm,
  EmailOtpConfigForm,
  LdapConfigForm,
  WhiteLabelConfigForm as WhiteLabelConfigFormValues,
  CustomDomainConfigForm as CustomDomainConfigFormValues,
} from '@/lib/schemas/realm-config'
import {
  parseTOTPConfig,
  parseBoolConfigValue,
  parseStringConfigValue,
  parseEmailConfig,
  buildTOTPConfigRequest,
  buildBoolConfigRow,
  buildStringConfigRow,
  buildEmailConfigRequest,
  parseSmsConfig,
  buildSmsConfigRequest,
  clearedEmailConfigKeys,
  clearedSmsConfigKeys,
  parseLdapConfig,
  buildLdapConfigRequest,
  normalizeWhiteLabelConfig,
  toUpdateWhiteLabelConfigRequest,
  normalizeCustomDomainConfig,
  toUpdateCustomDomainConfigRequest,
} from '@/lib/realm-config-utils'
import { EnterpriseIdentityTab } from '@/components/settings/enterprise-identity-tab'
import { enterprisePermissions } from '@/lib/enterprise-identity'
import { useEffect, useState, useRef } from 'react'
import { PageHeader, AccessDenied, RetryAlert } from '@/components/shared'
import {
  queryKeys,
  publicConfigQueryOptions,
  realmQueryOptions,
  emailStatusQueryOptions,
  smsStatusQueryOptions,
  phoneLoginRealmConfigQueryOptions,
  passkeyRealmConfigQueryOptions,
  emailOtpRealmConfigQueryOptions,
  ldapRealmConfigQueryOptions,
  whiteLabelRealmConfigQueryOptions,
  customDomainRealmConfigQueryOptions,
  legalAdminAgreementsQueryOptions,
  legalSettingsQueryOptions,
} from '@/data/query-options'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { updateRealmSchema, type UpdateRealmFormData } from '@/lib/schemas/realm'
import { platformSignupConfigSchema } from '@/lib/schemas/realm-config'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { TextField } from '@/components/shared/form-fields/text-field'
import { TextareaField } from '@/components/shared/form-fields/textarea-field'
import { m } from '@/paraglide/messages'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { useOptionalRouteParams, useResolvedRealmId } from '@/lib/realm-routing'

export const Route = createFileRoute('/$realmId/manage/settings')({
  component: SettingsPage,
})

function GeneralTab({ realmId }: { realmId: string }) {
  const { data: realm, isLoading } = useQuery(realmQueryOptions(realmId))
  const auth = useAuth()
  const canUpdate = auth.permissions?.includes(PERMISSION.SETTINGS_MANAGE) ?? false

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (data: UpdateRealmFormData) => {
      const result = await updateRealm({ path: { realmId }, body: data })
      if (result.error) throw result.error
      return result.data
    },
    getSuccessMessage: () => m['settings.realm_updated_success'](),
    invalidateQueries: [queryKeys.realm(realmId)],
  })

  const form = useAppForm({
    schema: updateRealmSchema,
    defaultValues: {
      name: '',
      description: '',
    },
    onSubmit: async ({ value }) => {
      await mutate(value).catch(() => {})
    },
  })

  useEffect(() => {
    if (realm?.name !== undefined) {
      form.setFieldValue('name', realm.name)
    }
    if (realm !== undefined) {
      form.setFieldValue('description', realm.description ?? '')
    }
  }, [realm, form])

  if (isLoading) return <div>{m['settings.general_loading']()}</div>

  return (
    <Card>
      <CardHeader>
        <CardTitle>{m['settings.realm_details']()}</CardTitle>
      </CardHeader>
      <CardContent className="space-y-5">
        <div className="space-y-2">
          <Label htmlFor="general-realm-id">{m['settings.general_realm_id_label']()}</Label>
          <Input
            id="general-realm-id"
            className="bg-muted font-mono"
            value={realmId}
            readOnly
            data-testid="general-realm-id"
          />
        </div>

        <AppForm>
          <form
            id="general-realm-form"
            onSubmit={async (e) => {
              e.preventDefault()
              await form.handleSubmit()
            }}
          >
            <TextField
              form={form}
              name="name"
              label={m['settings.general_realm_name_label']()}
              inputId="general-realm-name"
              dataTestId="general-realm-name-input"
              disabled={!canUpdate}
            />
            <div className="mt-4">
              <TextareaField
                form={form}
                name="description"
                label={m['settings.general_description_label']()}
                inputId="general-realm-description"
                dataTestId="general-realm-description-input"
                disabled={!canUpdate}
                rows={3}
              />
            </div>
            {canUpdate && (
              <div className="mt-5 flex justify-end border-t pt-4">
                <Button
                  type="submit"
                  form="general-realm-form"
                  disabled={isSubmitting}
                  data-testid="general-realm-save"
                >
                  {isSubmitting ? m['settings.general_saving']() : m['settings.general_save']()}
                </Button>
              </div>
            )}
          </form>
        </AppForm>
      </CardContent>
    </Card>
  )
}

/**
 * Maps a thrown white-label mutation error to a user-facing message. The
 * generated SDK rejects with an `ErrorResponse` ({ code, message }) on HTTP
 * failures; standard `Error` instances surface their message. Falls back to the
 * supplied default so a toast always shows something actionable.
 */
function resolveErrorMessage(error: unknown, fallback: string): string {
  return resolveApiError(error).message ? getErrorMessage(error) : fallback
}

/**
 * Maps a config-save mutation error to the toast message shared by every
 * settings-tab mutation: 401/403 get their dedicated permission copy, any
 * other failure falls back to the generic save-failed text (surfacing the
 * backend message when present).
 */
function resolveConfigSaveError(error: unknown): string {
  const status = resolveApiError(error).status
  return status === 401
    ? m['settings.config_save_unauthorized']()
    : status === 403
      ? m['settings.config_save_forbidden']()
      : resolveErrorMessage(error, m['settings.config_save_failed']())
}

export function SettingsPage() {
  const fallbackRealmId = useResolvedRealmId()
  const routeParams = useOptionalRouteParams<{ realmId?: string }>(Route)
  const realmId = routeParams.realmId ?? fallbackRealmId
  const isAdminRealm = realmId === ADMIN_REALM_ID
  const queryClient = useQueryClient()
  const auth = useAuth()
  const [activeTab, setActiveTab] = useState(() =>
    new URLSearchParams(window.location.search).get('tab') === 'enterprise-identity'
      ? 'enterprise-identity'
      : 'general'
  )
  const config = useQuery(publicConfigQueryOptions(realmId))
  const enabled = config.data?.enterpriseIdentityEnabled === true
  const enterprise = enterprisePermissions(enabled, auth.permissions)
  const leave = useRef<((action: () => void) => void) | null>(null)
  const denied = enabled && activeTab === 'enterprise-identity' && !enterprise.view

  const canViewConfig =
    auth.permissions?.some((p) => p.replace(':', '.') === PERMISSION.SETTINGS_VIEW) ?? false
  const canUpdateConfig = auth.permissions?.includes(PERMISSION.SETTINGS_MANAGE) ?? false

  const {
    data: configs = [],
    isLoadingError,
    isLoading,
    error,
    refetch,
  } = useQuery({
    queryKey: queryKeys.realmConfigs(realmId),
    queryFn: async () => {
      const response = await listRealmConfigs({})
      if (response.error) {
        throw response.error
      }
      return response.data
    },
    enabled: !!realmId && canViewConfig,
  })

  const { data: emailStatusData, error: emailStatusQueryError } = useQuery({
    ...emailStatusQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // SMS channel status via GET /api/configs/sms/status. Drives the status
  // badge and the phone-login switch's fail-closed disabled gate.
  const { data: smsStatusData, error: smsStatusQueryError } = useQuery({
    ...smsStatusQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // Phone-login switch config via GET /api/realms/{realmId}/config/phone-login.
  // Loading/error are surfaced to the SMS tab: the switch form seeds its
  // defaultValues once at mount, so it must not render before the query
  // settles (a late/failed query would invite saving seed defaults over the
  // real config, silently disabling phone login).
  const {
    data: phoneLoginConfigData,
    isLoading: isPhoneLoginLoading,
    error: phoneLoginQueryError,
  } = useQuery({
    ...phoneLoginRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // Passkey Realm config via dedicated endpoint (GET /api/realms/{realmId}/config/passkey)
  const { data: passkeyConfigData } = useQuery({
    ...passkeyRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // Email-OTP Realm config via dedicated endpoint
  // (GET /api/realms/{realmId}/config/email-otp). Requires `settings.view`;
  // consumed by the Settings → Security "Email code" tab.
  const { data: emailOtpConfigData } = useQuery({
    ...emailOtpRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // LDAP directory config rows via the generic configs by-type list
  // (GET /api/configs/ldap). Requires `settings.view`; consumed by
  // the Settings "Corporate directory (LDAP)" tab. Dedicated query (instead of
  // the page-wide list-all) so saving only invalidates the LDAP keys.
  const { data: ldapConfigData, isLoading: isLdapConfigLoading } = useQuery({
    ...ldapRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // White-label management state (published / draft / hasPrevious) via
  // GET /api/realms/{realmId}/config/white-label. Requires `settings.view`.
  const { data: whiteLabelConfigData, isLoading: isWhiteLabelLoading } = useQuery({
    ...whiteLabelRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // Custom-domain management state (published / status) via
  // GET /api/realms/{realmId}/config/custom-domain. Requires `settings.view`.
  const {
    data: customDomainConfigData,
    isLoading: isCustomDomainLoading,
    isFetching: isCustomDomainRefreshing,
    refetch: refetchCustomDomainStatus,
  } = useQuery({
    ...customDomainRealmConfigQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })

  // Legal agreement sources via GET /api/legal/admin/agreements (summaries
  // only — the same key the legal tab's own query uses, so no extra request
  // once both mount). Feeds the registration tab's agreements reminder:
  // enabling signup while an agreement still rides the platform default
  // template intercepts the save with a dialog. Unknown (loading/failed)
  // fails open to "needs configuring" so the reminder errs on showing.
  // The reminder is moot while the realm's legal consent switch is off —
  // internal deployments enable registration without custom agreements.
  const { data: legalAgreementsData } = useQuery({
    ...legalAdminAgreementsQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })
  const { data: legalSettingsData } = useQuery({
    ...legalSettingsQueryOptions(realmId),
    enabled: !!realmId && canViewConfig,
  })
  const legalConsentEnabled = legalSettingsData?.enabled ?? true
  const agreementsUsingDefault =
    legalConsentEnabled &&
    (legalAgreementsData?.agreements?.some((agreement) => agreement.source === 'default') ?? true)

  const mutation = useMutation({
    mutationFn: (configs: UpsertRealmConfigRequest[]) =>
      batchUpsertRealmConfigs({
        body: { configs },
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.realmConfigs(realmId) })
      toast.success(m['settings.config_saved_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save config:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // Clearing the welcome-email Reply-To deletes its row (see
  // saveWelcomeEmailConfig); silent on success — the follow-up save toast is
  // the user-facing confirmation.
  const deleteWelcomeEmailReplyToMutation = useMutation({
    mutationFn: () =>
      deleteRealmConfig({
        path: { configType: 'welcome_email', configKey: 'reply_to' },
      }).then((response) => {
        // 404 = the row was already cleared elsewhere: the clear's end state
        // is achieved, so it resolves as success (idempotent) instead of
        // failing an otherwise achievable save.
        if (response.error && response.response?.status !== 404) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.realmConfigs(realmId) })
    },
    onError: (error: unknown) => {
      console.error('Failed to clear welcome email reply_to:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // Dedicated Passkey config mutation (PUT /api/realms/{realmId}/config/passkey).
  // Passkey uses its own camelCase endpoint (see passkeyConfigSchema), distinct
  // from the generic snake_case realm_configs store used by TOTP/Turnstile/etc.
  const passkeyMutation = useMutation({
    mutationFn: (config: PasskeyConfigForm) =>
      handleUpdateRealmPasskeyConfig({
        path: { realmId },
        body: {
          enabled: config.enabled,
          forceEnabled: config.forceEnabled,
          userVerification: config.userVerification,
          crossPlatformAuthenticator: config.crossPlatformAuthenticator,
        },
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.passkeyRealmConfig(realmId) })
      toast.success(m['settings.config_saved_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save passkey config:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // Dedicated Email-OTP config mutation (PUT /api/realms/{realmId}/config/email-otp).
  // Email-OTP uses its own camelCase endpoint (see emailOtpConfigSchema), distinct
  // from the generic snake_case realm_configs store used by TOTP/Turnstile/etc.
  const emailOtpMutation = useMutation({
    mutationFn: (config: EmailOtpConfigForm) =>
      handleUpdateRealmEmailOtpConfig({
        path: { realmId },
        body: {
          enabled: config.enabled,
          autoRegister: config.autoRegister,
        },
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.emailOtpRealmConfig(realmId) })
      toast.success(m['settings.config_saved_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save email-otp config:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // Phone-login switch mutation (PUT /api/realms/{realmId}/config/phone-login).
  // Saving flips THREE visible surfaces: the switch form itself,
  // the login-page SMS entry (public `phoneLoginStatus`) and the Security-page
  // binding entry (`userPhoneStatus` gating matrix). All three are
  // invalidated — the LDAP precedent (public status invalidation on save),
  // not the email-OTP one which leaves its public status stale for up to 2min.
  const phoneLoginMutation = useMutation({
    mutationFn: (config: PhoneLoginConfigForm) =>
      updateRealmPhoneLoginConfig({
        path: { realmId },
        body: {
          enabled: config.enabled,
          defaultCountryCode: config.defaultCountryCode,
        },
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.phoneLoginRealmConfig(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.phoneLoginStatus(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.userPhoneStatus() })
      toast.success(m['settings.config_saved_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save phone-login config:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // LDAP directory config mutation (generic configs batch upsert). Saving the
  // `settings` row can flip the login-page entry visibility, so it also
  // invalidates the public `ldapStatus` query (same rationale as white-label
  // publish invalidating `publicConfig`).
  const ldapMutation = useMutation({
    mutationFn: (config: LdapConfigForm) =>
      batchUpsertRealmConfigs({
        body: { configs: buildLdapConfigRequest(config) },
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.ldapRealmConfig(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.ldapStatus(realmId) })
      toast.success(m['settings.config_saved_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save LDAP config:', error)
      toast.error(resolveConfigSaveError(error))
    },
  })

  // Invalidate boundary: save-draft / discard-draft touch only
  // the admin draft state, so they invalidate `whiteLabelRealmConfig` only.
  // publish / restore change the published config, so they additionally
  // invalidate `publicConfig(realmId)` — otherwise the terminal-user auth
  // pages keep serving the stale published branding.
  const saveWhiteLabelDraftMutation = useMutation({
    mutationFn: (config: WhiteLabelConfigFormValues) =>
      handleSaveWhiteLabelDraft({
        path: { realmId },
        body: toUpdateWhiteLabelConfigRequest(config),
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.whiteLabelRealmConfig(realmId) })
      toast.success(m['settings.white_label.save_draft_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to save white-label draft:', error)
      toast.error(resolveErrorMessage(error, m['settings.white_label.save_failed']()))
    },
  })

  const publishWhiteLabelMutation = useMutation({
    mutationFn: (config: WhiteLabelConfigFormValues) =>
      handlePublishWhiteLabelConfig({
        path: { realmId },
        body: toUpdateWhiteLabelConfigRequest(config),
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.whiteLabelRealmConfig(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.publicConfig(realmId) })
      toast.success(m['settings.white_label.publish_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to publish white-label config:', error)
      toast.error(resolveErrorMessage(error, m['settings.white_label.publish_failed']()))
    },
  })

  const discardWhiteLabelDraftMutation = useMutation({
    mutationFn: () =>
      handleDiscardWhiteLabelDraft({ path: { realmId } }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.whiteLabelRealmConfig(realmId) })
      toast.success(m['settings.white_label.discard_draft_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to discard white-label draft:', error)
      toast.error(resolveErrorMessage(error, m['settings.white_label.discard_failed']()))
    },
  })

  const restoreWhiteLabelMutation = useMutation({
    mutationFn: () =>
      handleRestoreWhiteLabelConfig({ path: { realmId } }).then((response) => {
        if (response.error) throw response.error
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.whiteLabelRealmConfig(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.publicConfig(realmId) })
      toast.success(m['settings.white_label.restore_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to restore white-label config:', error)
      toast.error(resolveErrorMessage(error, m['settings.white_label.restore_failed']()))
    },
  })

  // A single update writes the published config + host→realm mapping in one
  // step, so it always changes what terminal-user auth pages serve and must
  // invalidate `publicConfig(realmId)` as well as `customDomainRealmConfig`.
  // The rethrow carries the HTTP `status` onto the thrown body
  // (`{ ...body, status }`): `onError` needs it to route 409 to the dedicated
  // localized `domain_in_use` message. The raw `response.error` is the parsed
  // JSON body and does NOT carry `.status`, so `onError` cannot distinguish a
  // 409 from a 400/500 without it.
  const updateCustomDomainMutation = useMutation({
    mutationFn: (config: CustomDomainConfigFormValues) =>
      handleUpdateCustomDomainConfig({
        path: { realmId },
        body: toUpdateCustomDomainConfigRequest(config),
      }).then((response) => {
        if (response.error) {
          const status = response.response?.status
          throw status ? { ...response.error, status } : response.error
        }
        return response.data
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.customDomainRealmConfig(realmId) })
      queryClient.invalidateQueries({ queryKey: queryKeys.publicConfig(realmId) })
      toast.success(m['settings.custom_domain.save_success']())
    },
    onError: (error: unknown) => {
      console.error('Failed to update custom-domain config:', error)
      // 409 "hostname already in use" has a dedicated localized message; other
      // errors fall back to the generic save_failed string.
      const status = (error as { status?: number })?.status
      if (status === 409) {
        toast.error(m['settings.custom_domain.domain_in_use']())
      } else {
        toast.error(resolveErrorMessage(error, m['settings.custom_domain.save_failed']()))
      }
    },
  })

  if (denied) return <AccessDenied message={m['enterprise_identity.denied']()} />
  if (!canViewConfig) {
    return <AccessDenied message={m['settings.config_access_denied']()} />
  }

  if (isLoading) {
    return <div>{m['settings.config_loading']()}</div>
  }

  if (error && (isLoadingError || activeTab !== 'enterprise-identity' || !enterprise.view)) {
    // Page-level error with retry; the toast lives in an effect-free form —
    // a toast inside this render branch would fire again on every re-render.
    return (
      <div className="space-y-3">
        <p>{m['settings.config_error_loading']()}</p>
        <RetryAlert
          message={m['settings.config_failed_to_load']({ message: getErrorMessage(error) })}
          onRetry={() => refetch()}
        />
      </div>
    )
  }

  const totpConfig = parseTOTPConfig(configs || [])
  const registrationConfig: RegistrationConfigForm = {
    enabled: parseBoolConfigValue(configs, 'registration', 'enabled'),
    requireEmailVerification: parseBoolConfigValue(
      configs,
      'registration',
      'require_email_verification'
    ),
  }
  const emailConfig = parseEmailConfig(configs || [])
  const smsConfig = parseSmsConfig(configs || [])
  // Platform self-service signup is an admin-realm-only switch (DEC-001/009).
  // Parsed unconditionally; the tab/UI is gated on `realmId === 'admin'`.
  const platformSignupConfig: PlatformSignupConfigForm = {
    enabled: parseBoolConfigValue(configs, 'platform_signup'),
  }
  // US-WE-002: admin-realm-only switch + operator Reply-To, gated with the
  // platform-signup tab below.
  const welcomeEmailConfig: WelcomeEmailConfigForm = {
    enabled: parseBoolConfigValue(configs, 'welcome_email'),
    replyTo: parseStringConfigValue(configs, 'welcome_email', 'reply_to'),
  }

  // Derive Passkey form values from the dedicated endpoint response.
  // The API returns `userVerification` as a generic string; narrow it to the
  // schema enum, falling back to 'preferred' for unexpected values.
  const passkeyInitialConfig: PasskeyConfigForm | undefined = passkeyConfigData
    ? {
        enabled: passkeyConfigData.enabled,
        forceEnabled: passkeyConfigData.forceEnabled ?? false,
        userVerification:
          passkeyConfigData.userVerification === 'required' ? 'required' : 'preferred',
        crossPlatformAuthenticator: passkeyConfigData.crossPlatformAuthenticator,
      }
    : undefined

  function ensureConfigUpdateAllowed(): boolean {
    if (canUpdateConfig) return true
    toast.error(m['settings.config_modify_denied']())
    return false
  }

  async function saveTOTPConfig(config: TOTPConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    // The mutation's `onError` surfaces the failure toast and logs the error.
    // Swallow the rejected promise so it doesn't propagate as an unhandled
    // rejection (per vitest config, rejections are expected to be handled in
    // components). Sibling forms share this latent leak; see FE-T06 handoff.
    await mutation.mutateAsync([buildTOTPConfigRequest(config)]).catch(() => {})
  }

  async function saveRegistrationConfig(config: RegistrationConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await mutation
      .mutateAsync([
        buildBoolConfigRow('registration', 'enabled', config.enabled),
        buildBoolConfigRow(
          'registration',
          'require_email_verification',
          config.requireEmailVerification
        ),
      ])
      .catch(() => {})
  }

  async function savePlatformSignupConfig(config: PlatformSignupConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await mutation
      .mutateAsync([buildBoolConfigRow('platform_signup', 'enabled', config.enabled)])
      .catch(() => {})
  }

  async function saveWelcomeEmailConfig(config: WelcomeEmailConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    // The write boundary only accepts parseable mailboxes, so an emptied
    // Reply-To clears the stored address by deleting its row (a blank row
    // can never be upserted). The delete is issued whenever the input is
    // empty — the configs cache it used to consult can be stale — and a
    // row already gone answers 404, which counts as cleared. Any other
    // failure stops the save: the address is still in effect, so saving the
    // switch alone would misreport the outcome.
    const replyTo = config.replyTo.trim()
    if (!replyTo) {
      const cleared = await deleteWelcomeEmailReplyToMutation.mutateAsync().then(
        () => true,
        () => false
      )
      if (!cleared) return
    }

    await mutation
      .mutateAsync([
        buildBoolConfigRow('welcome_email', 'enabled', config.enabled),
        ...(replyTo ? [buildStringConfigRow('welcome_email', 'reply_to', replyTo)] : []),
      ])
      .catch(() => {})
  }

  // Cleared saved rows are deleted before the upsert (Reply-To precedent):
  // the batch upsert rejects empty `config_value` (#17), and skipping the row
  // would silently keep the stored value under a success toast. 404 = the row
  // is already gone; any other failure stops the save.
  async function deleteClearedConfigRows(
    configType: 'email' | 'sms',
    configKeys: string[]
  ): Promise<boolean> {
    let allCleared = true
    for (const configKey of configKeys) {
      const result = await deleteRealmConfig({ path: { configType, configKey } })
      if (result.error && result.response?.status !== 404) {
        toast.error(resolveConfigSaveError(result.error))
        allCleared = false
        break
      }
    }
    // Refresh even on failure: deletes before the failing one already landed.
    if (configKeys.length > 0) {
      queryClient.invalidateQueries({ queryKey: queryKeys.realmConfigs(realmId) })
    }
    return allCleared
  }

  async function saveEmailConfig(config: EmailConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    const cleared = await deleteClearedConfigRows(
      'email',
      clearedEmailConfigKeys(config, emailConfig)
    )
    if (!cleared) {
      // Stored rows may differ from the form even though the upsert was skipped.
      queryClient.invalidateQueries({ queryKey: queryKeys.emailStatus(realmId) })
      return
    }
    await mutation.mutateAsync(buildEmailConfigRequest(config)).catch(() => {})
    queryClient.invalidateQueries({ queryKey: queryKeys.emailStatus(realmId) })
  }

  async function saveSmsConfig(config: SmsConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    // The shared generic `mutation` invalidates `realmConfigs`; the status
    // badge + switch gate additionally need `smsStatus` (email precedent).
    const cleared = await deleteClearedConfigRows('sms', clearedSmsConfigKeys(config, smsConfig))
    if (!cleared) {
      queryClient.invalidateQueries({ queryKey: queryKeys.smsStatus(realmId) })
      return
    }
    await mutation.mutateAsync(buildSmsConfigRequest(config)).catch(() => {})
    queryClient.invalidateQueries({ queryKey: queryKeys.smsStatus(realmId) })
  }

  async function savePhoneLoginConfig(config: PhoneLoginConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await phoneLoginMutation.mutateAsync(config).catch(() => {})
  }

  async function savePasskeyConfig(config: PasskeyConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await passkeyMutation.mutateAsync(config).catch(() => {})
  }

  async function saveEmailOtpConfig(config: EmailOtpConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await emailOtpMutation.mutateAsync(config).catch(() => {})
  }

  async function saveLdapConfig(config: LdapConfigForm) {
    if (!ensureConfigUpdateAllowed()) return

    await ldapMutation.mutateAsync(config).catch(() => {})
  }

  // Each wrapper guards `settings.manage` (matching sibling forms) and swallows
  // the rejected promise — the mutation's `onError` already surfaces the toast.
  async function saveWhiteLabelDraft(config: WhiteLabelConfigFormValues) {
    if (!ensureConfigUpdateAllowed()) return

    await saveWhiteLabelDraftMutation.mutateAsync(config).catch(() => {})
  }

  async function publishWhiteLabel(config: WhiteLabelConfigFormValues) {
    if (!ensureConfigUpdateAllowed()) return

    await publishWhiteLabelMutation.mutateAsync(config).catch(() => {})
  }

  async function discardWhiteLabelDraft() {
    if (!ensureConfigUpdateAllowed()) return

    await discardWhiteLabelDraftMutation.mutateAsync().catch(() => {})
  }

  async function restoreWhiteLabel() {
    if (!ensureConfigUpdateAllowed()) return

    await restoreWhiteLabelMutation.mutateAsync().catch(() => {})
  }

  // Guards `settings.manage` and swallows the rejected promise — the mutation's
  // `onError` already surfaces the toast.
  async function updateCustomDomain(config: CustomDomainConfigFormValues) {
    if (!ensureConfigUpdateAllowed()) return

    await updateCustomDomainMutation.mutateAsync(config).catch(() => {})
  }

  return (
    <div className="mx-auto max-w-6xl space-y-4" data-testid="settings-page">
      <PageHeader title={m['settings.page_title']()} />

      <SettingsNavigation
        enterprise={enterprise.view}
        active={activeTab}
        onChange={(id) =>
          leave.current ? leave.current(() => setActiveTab(id)) : setActiveTab(id)
        }
        isAdminRealm={isAdminRealm}
      >
        {enterprise.view && (
          <TabsContent value="enterprise-identity">
            <EnterpriseIdentityTab
              key={realmId}
              realmId={realmId}
              manage={enterprise.manage}
              leave={leave}
            />
          </TabsContent>
        )}
        <TabsContent value="saml-idp">
          <SamlIdpTab canManage={canUpdateConfig} />
        </TabsContent>
        <TabsContent value="general">
          <GeneralTab realmId={realmId} />
        </TabsContent>

        <TabsContent value="totp">
          <TOTPConfigFormComponent
            initialConfig={totpConfig}
            onSave={saveTOTPConfig}
            isLoading={isLoading}
            disabled={!canUpdateConfig}
          />
        </TabsContent>

        <TabsContent value="passkey">
          <PasskeyConfigFormComponent
            initialConfig={passkeyInitialConfig}
            onSave={savePasskeyConfig}
            isLoading={isLoading}
            disabled={!canUpdateConfig}
          />
        </TabsContent>

        <TabsContent value="registration">
          <RegistrationConfigFormComponent
            initialConfig={registrationConfig}
            onSave={saveRegistrationConfig}
            isLoading={isLoading}
            disabled={!canUpdateConfig}
            emailConfigured={emailStatusData?.configured ?? false}
            agreementsUsingDefault={agreementsUsingDefault}
            onGoToLegal={() => setActiveTab('legal')}
          />
        </TabsContent>

        <TabsContent value="email">
          <div className="space-y-6">
            <EmailConfigFormComponent
              initialConfig={emailConfig}
              onSave={saveEmailConfig}
              isLoading={isLoading}
              disabled={!canUpdateConfig}
              emailStatus={emailStatusData ?? null}
              emailStatusError={
                emailStatusQueryError instanceof Error ? emailStatusQueryError.message : null
              }
              emailOtpInitialConfig={emailOtpConfigData ?? undefined}
              onSaveEmailOtp={saveEmailOtpConfig}
            />
            {/* Self-contained panel (own query/mutations): the channel-config
                form and template management are independent data surfaces. */}
            <EmailTemplatesPanel realmId={realmId} canManage={canUpdateConfig} />
          </div>
        </TabsContent>

        {/* forceMount: Radix unmounts inactive TabsContent by default, which
            would discard the routing editor's unsaved draft on every tab
            switch; its query is focus-refetch-free and refreshes via
            invalidation only. */}
        <TabsContent value="sms" forceMount className="data-[state=inactive]:hidden">
          <div className="space-y-6">
            <SmsConfigFormComponent
              initialConfig={smsConfig}
              onSave={saveSmsConfig}
              isLoading={isLoading}
              disabled={!canUpdateConfig}
              smsStatus={smsStatusData ?? null}
              smsStatusError={
                smsStatusQueryError instanceof Error ? smsStatusQueryError.message : null
              }
              phoneLoginInitialConfig={phoneLoginConfigData ?? undefined}
              phoneLoginLoading={isPhoneLoginLoading}
              phoneLoginError={
                phoneLoginQueryError instanceof Error ? phoneLoginQueryError.message : null
              }
              onSavePhoneLogin={savePhoneLoginConfig}
            />
            <SmsRoutingPanel
              realmId={realmId}
              canManage={canUpdateConfig}
              smsStatus={smsStatusData ?? null}
              phoneLoginEnabled={phoneLoginConfigData?.enabled ?? false}
            />
          </div>
        </TabsContent>

        <TabsContent value="ldap">
          {(() => {
            // Fail-closed defaults while the query loads or on a malformed
            // stored row; once data arrives the query re-renders the form.
            const ldapState = parseLdapConfig(ldapConfigData ?? [])

            if (isLdapConfigLoading && !ldapConfigData) {
              return <div>{m['settings.config_loading']()}</div>
            }

            return (
              <LdapConfigFormComponent
                initialConfig={ldapState}
                hasBindPassword={ldapState.hasBindPassword}
                onSave={saveLdapConfig}
                isLoading={isLdapConfigLoading}
                disabled={!canUpdateConfig}
              />
            )
          })()}
        </TabsContent>

        <TabsContent value="providers">
          <ProviderConfigPage realmId={realmId} />
        </TabsContent>

        <TabsContent value="user-attributes">
          <UserAttributesPanel realmId={realmId} canManage={canUpdateConfig} />
        </TabsContent>
        <TabsContent value="legal">
          <LegalAgreementTab realmId={realmId} canManage={canUpdateConfig} />
        </TabsContent>

        <TabsContent value="white-label">
          {(() => {
            // The form edits `draft ?? published`. When the query is still
            // loading (or returned nothing), fall back to an empty config so the
            // tab renders immediately; once data arrives the query re-renders.
            const wlState = whiteLabelConfigData
            const initialConfig = wlState
              ? normalizeWhiteLabelConfig(wlState.draft ?? wlState.published)
              : normalizeWhiteLabelConfig(null)
            const hasDraft = !!wlState?.draft
            const hasPrevious = !!wlState?.hasPrevious

            if (isWhiteLabelLoading && !wlState) {
              return <div>{m['settings.config_loading']()}</div>
            }

            return (
              <WhiteLabelConfigFormComponent
                initialConfig={initialConfig}
                hasDraft={hasDraft}
                hasPrevious={hasPrevious}
                disabled={!canUpdateConfig}
                onSaveDraft={saveWhiteLabelDraft}
                onPublish={publishWhiteLabel}
                onDiscardDraft={discardWhiteLabelDraft}
                onRestore={restoreWhiteLabel}
                isSavingDraft={saveWhiteLabelDraftMutation.isPending}
                isPublishing={publishWhiteLabelMutation.isPending}
                isDiscarding={discardWhiteLabelDraftMutation.isPending}
                isRestoring={restoreWhiteLabelMutation.isPending}
              />
            )
          })()}
        </TabsContent>

        <TabsContent value="custom-domain">
          {(() => {
            // The form edits the published config directly (single-state model).
            // When the query is still loading (or returned nothing), fall back to
            // an empty config so the tab renders immediately; once data arrives
            // the query re-renders.
            const cdState = customDomainConfigData
            const initialConfig = normalizeCustomDomainConfig(cdState?.published)
            const cnameTarget = cdState?.cnameTarget ?? ''
            const status = cdState?.status ?? null

            if (isCustomDomainLoading && !cdState) {
              return <div>{m['settings.config_loading']()}</div>
            }

            return (
              <CustomDomainConfigFormComponent
                initialConfig={initialConfig}
                disabled={!canUpdateConfig}
                cnameTarget={cnameTarget}
                status={status}
                onRefreshStatus={() => {
                  void refetchCustomDomainStatus()
                }}
                isRefreshing={isCustomDomainRefreshing}
                onSave={updateCustomDomain}
                isSaving={updateCustomDomainMutation.isPending}
              />
            )
          })()}
        </TabsContent>
        <TabsContent value="external-mcp">
          <ExternalMcpResourcesTab realmId={realmId} canManage={canUpdateConfig} />
        </TabsContent>

        {isAdminRealm && (
          <TabsContent value="platform-signup">
            <div className="space-y-6">
              <SingleSwitchConfigForm
                schema={platformSignupConfigSchema}
                idPrefix="platform-signup"
                title={m['settings.platform_signup.title']()}
                description={m['settings.platform_signup.description']()}
                switchLabel={m['settings.platform_signup.enable_label']()}
                switchDescription={m['settings.platform_signup.enable_description']()}
                initialConfig={platformSignupConfig}
                onSave={savePlatformSignupConfig}
                isLoading={isLoading}
                disabled={!canUpdateConfig}
              />
              <WelcomeEmailConfigFormComponent
                initialConfig={welcomeEmailConfig}
                onSave={saveWelcomeEmailConfig}
                isLoading={isLoading}
                disabled={!canUpdateConfig}
              />
            </div>
          </TabsContent>
        )}
      </SettingsNavigation>
    </div>
  )
}
