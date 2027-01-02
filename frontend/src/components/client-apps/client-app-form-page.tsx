import { ClientAppAssignmentsTab } from './client-app-assignments-tab'
import { ClientAppSamlSpTab } from './client-app-saml-sp-tab'
import { ClientAppScimOutboundTab } from './client-app-scim-outbound-tab'
import { ConfirmDialog } from '@/components/shared'
import { useQueryClient } from '@tanstack/react-query'
import { getAppScimOutboundConfig } from '@/lib/api-generated'
import { handleApiResponse } from '@/lib/api-utils'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { useRef, useState } from 'react'
import {
  clientPhonePolicySchema,
  createClientAppSchema,
  updateClientAppSchema,
  DEFAULT_BROWSER_REFRESH_TTL_SECONDS,
  type CreateClientAppFormData,
  type UpdateClientAppFormData,
} from '@/lib/schemas/client-app-forms'
import { createClientApp, updateClientApp } from '@/lib/api-generated'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { useNavigate } from '@tanstack/react-router'
import { Tabs, TabsList, TabsTrigger, TabsContent } from '@/components/ui/tabs'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Textarea } from '@/components/ui/textarea'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { RedirectUrisInput, type UriItem } from '@/components/client-apps/redirect-uris-input'
import { ClientSecretResultDialog } from '@/components/shared/client-secret-result-dialog'
import { RegenerateSecretDialog } from '@/components/client-apps/regenerate-secret-dialog'
import { useFormExitGuard } from '@/hooks/use-unsaved-changes-guard'
import { UnsavedChangesGuardDialog } from '@/components/shared'
import { getFieldErrorMessage, hasFieldError } from '@/lib/form-utils'
import { FieldError } from '@/components/shared/form-fields/field-error'
import { fieldErrorAriaProps } from '@/lib/form-utils'
import { queryKeys } from '@/data/query-options'
import { ArrowLeft, Info } from 'lucide-react'
import type { ClientAppItem } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'
import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'

// Derived from the schema so the dropdown can never drift from the accepted values.
const PHONE_POLICY_OPTIONS = clientPhonePolicySchema.options

type PhonePolicyOption = (typeof PHONE_POLICY_OPTIONS)[number]

function phonePolicyLabel(policy: PhonePolicyOption): string {
  return m[`client_apps.phone_policy_${policy}`]()
}

function transformToUriItems(uris: string[]): UriItem[] {
  return uris.map((uri, index) => ({
    id: `init-${index}-${Date.now()}`,
    value: uri,
    isValid: true,
  }))
}

function transformFromUriItems(items: UriItem[]): string[] {
  return items.filter((item) => item.isValid).map((item) => item.value)
}

/** Presets for the browser refresh token family absolute TTL (design §4.3.2). */
const BROWSER_REFRESH_TTL_PRESETS = [
  { label: '1d', value: 86400 },
  { label: '7d', value: 604800 },
  { label: '14d', value: 1209600 },
  { label: '30d', value: 2592000 },
  { label: '60d', value: 5184000 },
  { label: '90d', value: 7776000 },
]

// Field → owning tab: validation can fail on a field inside an inactive tab
// (e.g. required redirect URIs while on Basic) and the submit handler jumps
// there so the error renders. Fields not listed here belong to the Security tab.
const FIELD_TABS: Record<string, string> = {
  clientId: 'basic',
  loginUrl: 'basic',
  name: 'basic',
  description: 'basic',
  redirectUris: 'redirect-uris',
  iconUrl: 'appearance',
}

interface ClientAppFormPageProps {
  mode: 'create' | 'edit'
  realmId: string
  canManage?: boolean
  clientApp?: ClientAppItem
}

export function ClientAppFormPage({
  mode,
  realmId,
  clientApp,
  canManage = true,
}: ClientAppFormPageProps) {
  const isCreate = mode === 'create'
  const navigate = useNavigate()
  const realmContext = useResolvedRealmContext()
  const clientAppsPath = realmPath({ ...realmContext, realmId }, '/manage/client-apps')
  const [activeTab, setActiveTab] = useState('basic')
  // The API derives this from the backend's single builtin-client list; keep
  // it the only source of truth instead of duplicating client IDs here.
  const builtin = clientApp?.isSystemBuiltin ?? false
  const enterprise = clientApp && !builtin
  const cache = useQueryClient()
  const [dirty, setDirty] = useState(false)
  const [target, setTarget] = useState('')
  const [gate, setGate] = useState<UpdateClientAppFormData | null>(null)
  // The values actually sent on the last submit; onSuccess resets from these,
  // not from the live form, so edits made while the request is in flight stay
  // visibly unsaved instead of being silently marked as saved.
  const submitted = useRef<UpdateClientAppFormData | null>(null)
  const [restricted, setRestricted] = useState(!!clientApp?.assignmentRequired)
  const [createdSecret, setCreatedSecret] = useState<string | null>(null)
  // Edit-only: a submit with regenerateSecret on holds here until the
  // RegenerateSecretDialog confirms — rotating the secret invalidates every
  // integration's current credential and must not ride along a normal save.
  const [pendingRegenerateSubmit, setPendingRegenerateSubmit] =
    useState<UpdateClientAppFormData | null>(null)
  // Set by the assignment-gate dialog so the resubmitted submit skips the
  // gate and reaches the single dispatch path below.
  const gateConfirmedRef = useRef(false)

  const handleCancel = () => {
    navigate({ to: clientAppsPath })
  }

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: (data: CreateClientAppFormData | UpdateClientAppFormData) => {
      if (isCreate) {
        const createData = data as CreateClientAppFormData
        // turnstileSecretKey is write-only; omit when empty so create leaves the server-side secret unset.
        const { turnstileSecretKey: _createSecret, ...createRest } = createData
        const createBody: CreateClientAppFormData = {
          ...createRest,
          ...(createData.turnstileSecretKey && createData.turnstileSecretKey.length > 0
            ? { turnstileSecretKey: createData.turnstileSecretKey }
            : {}),
        }
        return createClientApp({
          body: createBody,
        }).then((response) => {
          if (response.error) throw response.error
          return response.data
        })
      }
      const updateData = data as UpdateClientAppFormData
      // Write-only secret: empty value = leave stored secret untouched; non-empty replaces it.
      const { turnstileSecretKey: _updateSecret, ...updateRest } = updateData
      const updateBody: UpdateClientAppFormData = {
        ...updateRest,
        ...(updateData.turnstileSecretKey && updateData.turnstileSecretKey.length > 0
          ? { turnstileSecretKey: updateData.turnstileSecretKey }
          : {}),
      }
      return updateClientApp({
        path: { clientAppId: clientApp!.id },
        body: updateBody,
      }).then((response) => {
        if (response.error) throw response.error
        return response.data
      })
    },
    getSuccessMessage: (data) =>
      data?.clientSecret
        ? ''
        : isCreate
          ? m['client_apps.created_success']()
          : m['client_apps.updated_success'](),
    invalidateQueries: [
      queryKeys.clientAppsList(realmId),
      // Phone-policy changes must reach the login page gating and the
      // Security page immediately.
      queryKeys.phoneLoginStatus(realmId),
      queryKeys.userPhoneStatus(),
      ...(isCreate ? [] : [queryKeys.clientApp(realmId, clientApp!.id)]),
    ],
    onSuccess: (data) => {
      if (!isCreate) {
        const values = submitted.current ?? form.state.values
        setRestricted(!!values.assignmentRequired)
        form.reset({ ...values, turnstileSecretKey: '', regenerateSecret: false })
        cache.invalidateQueries({ queryKey: queryKeys.eic(realmId) })
        if (!data?.clientSecret) return
        // One-time secret (edit with regenerateSecret): keep the form open
        // behind an acknowledgement modal; navigate after it closes.
        markSaved()
        setCreatedSecret(data.clientSecret)
        return
      }
      if (data?.clientSecret) {
        markSaved()
        setCreatedSecret(data.clientSecret)
        return
      }
      markSaved()
      navigate({ to: clientAppsPath })
    },
  })

  const form = useAppForm({
    schema: isCreate ? createClientAppSchema : updateClientAppSchema,
    defaultValues: isCreate
      ? ({
          clientId: '',
          name: '',
          description: '',
          redirectUris: [],
          loginUrl: '',
          assignmentRequired: false,
          requireMfa: false,
          iconUrl: '',
          enabled: true,
          browserRefreshAbsoluteTtlSeconds: DEFAULT_BROWSER_REFRESH_TTL_SECONDS,
          allowedOrigins: [],
          deviceCodeGrantEnabled: false,
          turnstileEnabled: false,
          turnstileSiteKey: '',
          turnstileSecretKey: '',
          phonePolicy: 'inherit',
          allowPhoneRead: false,
          defaultLocale: '',
        } as CreateClientAppFormData)
      : ({
          name: clientApp?.name ?? '',
          description: clientApp?.description ?? '',
          redirectUris: clientApp?.redirectUris ?? [],
          ...(!builtin
            ? {
                loginUrl: clientApp?.loginUrl ?? '',
                assignmentRequired: restricted,
                requireMfa: clientApp?.requireMfa ?? false,
              }
            : {}),
          iconUrl: clientApp?.iconUrl ?? '',
          enabled: clientApp?.enabled ?? true,
          browserRefreshAbsoluteTtlSeconds:
            clientApp?.browserRefreshAbsoluteTtlSeconds ?? DEFAULT_BROWSER_REFRESH_TTL_SECONDS,
          allowedOrigins: clientApp?.allowedOrigins ?? [],
          deviceCodeGrantEnabled: clientApp?.deviceCodeGrantEnabled ?? false,
          regenerateSecret: false,
          turnstileEnabled: clientApp?.turnstileEnabled ?? false,
          turnstileSiteKey: clientApp?.turnstileSiteKey ?? '',
          // Never pre-fill the write-only secret; empty = leave stored secret untouched.
          turnstileSecretKey: '',
          phonePolicy: clientApp?.phonePolicy ?? 'inherit',
          allowPhoneRead: clientApp?.allowPhoneRead ?? false,
          // Empty string = unset; sending "" on save clears the stored value.
          defaultLocale: clientApp?.defaultLocale ?? '',
        } as UpdateClientAppFormData),
    onSubmit: async ({ value }) => {
      if (!canManage) return
      const enablesAssignment = (value as UpdateClientAppFormData).assignmentRequired
      if (enterprise && value.assignmentRequired !== restricted) {
        if (enablesAssignment) {
          if (!gateConfirmedRef.current) {
            setGate(value as UpdateClientAppFormData)
            return
          }
          gateConfirmedRef.current = false
        } else {
          // Backend rejects disabling while outbound SCIM is on; this pre-check
          // only warns the admin early so SCIM can be disabled first.
          try {
            const config = handleApiResponse(
              await getAppScimOutboundConfig({ path: { clientAppId: clientApp.id } })
            )
            if (config.enabled) {
              toast.error(m['eic.disableScim']())
              return
            }
          } catch {
            // fall through: let the backend decide
          }
        }
      }
      if (!isCreate && (value as UpdateClientAppFormData).regenerateSecret) {
        setPendingRegenerateSubmit(value as UpdateClientAppFormData)
        return
      }
      submitted.current = value as UpdateClientAppFormData
      await mutate(value).catch(() => {})
    },
  })

  const { blocker: unsavedChangesBlocker, markSaved } = useFormExitGuard(
    () => form.state.isDirty || dirty
  )
  const separate = (tab: string) => ['assignments', 'saml-sp', 'scim-outbound'].includes(tab)
  function switchTab(next: string) {
    if (next !== activeTab && (dirty || (separate(next) && form.state.isDirty))) setTarget(next)
    else setActiveTab(next)
  }
  const security = () => switchTab('security')

  const handleSubmitSurfacingHiddenErrors = () => {
    const result = (isCreate ? createClientAppSchema : updateClientAppSchema).safeParse(
      form.state.values
    )
    if (!result.success) {
      // Standard submit delivers errors to mounted fields; inactive-tab fields are
      // unmounted and never receive them, so the first issue's meta is set directly
      // and its tab becomes active — without this, Create fails silently.
      void form.handleSubmit().then(() => {
        const issue = result.error.issues[0]
        const fieldName = String(issue.path[0] ?? '')
        setActiveTab(FIELD_TABS[fieldName] ?? 'security')
        // eslint-disable-next-line @typescript-eslint/no-explicit-any -- dynamic field name from the zod issue path
        form.setFieldMeta(fieldName as any, (meta: any) => ({
          ...meta,
          errorMap: { onSubmit: issue.message },
        }))
      })
      return
    }
    form.handleSubmit()
  }

  return (
    <div className="space-y-6" data-testid="client-app-form-page">
      <div className="flex items-center gap-4">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={handleCancel}
          aria-label={m['common.back']()}
          data-testid="client-app-form-back-button"
        >
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div>
          <h1 className="text-2xl font-bold" data-testid="page-title">
            {isCreate ? m['client_apps.create_title']() : m['client_apps.edit_title']()}
          </h1>
          <p className="text-muted-foreground text-sm">
            {isCreate ? m['client_apps.create_description']() : m['client_apps.edit_description']()}
          </p>
        </div>
      </div>

      <Tabs value={activeTab} onValueChange={switchTab} className="w-full">
        <TabsList className="w-full h-auto flex-wrap [&_button]:min-h-11">
          <TabsTrigger value="basic" data-testid="tab-basic">
            {m['client_apps.tab_basic']()}
          </TabsTrigger>
          <TabsTrigger value="redirect-uris" data-testid="tab-redirect-uris">
            {m['client_apps.tab_redirect_uris']()}
          </TabsTrigger>
          <TabsTrigger value="security" data-testid="tab-security">
            {m['client_apps.tab_security']()}
          </TabsTrigger>
          <TabsTrigger value="appearance" data-testid="tab-appearance">
            {m['client_apps.tab_appearance']()}
          </TabsTrigger>

          {enterprise && (
            <>
              <TabsTrigger value="assignments">{m['eic.assignments']()}</TabsTrigger>
              <TabsTrigger value="saml-sp">SAML SP</TabsTrigger>
              <TabsTrigger value="scim-outbound">{m['eic.scim']()}</TabsTrigger>
            </>
          )}
        </TabsList>
        {!separate(activeTab) && (
          <AppForm>
            <form
              onSubmit={(e) => {
                e.preventDefault()
                e.stopPropagation()
                handleSubmitSurfacingHiddenErrors()
              }}
              className="max-w-4xl space-y-6"
            >
              <fieldset className="min-w-0" disabled={!canManage || isSubmitting}>
                <TabsContent value="basic" className="space-y-4 mt-4">
                  {' '}
                  {!builtin && (
                    <form.Field
                      name="loginUrl"
                      children={(field) => (
                        <div>
                          <label>
                            {m['eic.loginUrl']()}
                            <Input
                              className="min-h-11"
                              value={field.state.value ?? ''}
                              onChange={(e) => field.handleChange(e.target.value)}
                              aria-invalid={!field.state.meta.isValid}
                              aria-describedby="login-url-error"
                            />
                          </label>
                          {!field.state.meta.isValid && (
                            <p role="alert" id="login-url-error">
                              {m['eic.badUrl']()}
                            </p>
                          )}
                        </div>
                      )}
                    />
                  )}
                  {isCreate ? (
                    <form.Field
                      name="clientId"
                      children={(field) => (
                        <div className="space-y-2">
                          <Label htmlFor="client-id">
                            {m['client_apps.form_client_id_label']()}
                          </Label>
                          <Input
                            id="client-id"
                            value={field.state.value ?? ''}
                            onChange={(e) => field.handleChange(e.target.value)}
                            placeholder={m['client_apps.form_client_id_placeholder']()}
                            data-testid="client-id-input"
                            {...fieldErrorAriaProps(
                              'client-id',
                              hasFieldError(field.state.meta, form.state.isSubmitted)
                            )}
                          />
                          {(field.state.meta.isTouched || form.state.isSubmitted) &&
                            field.state.meta.errors.length > 0 && (
                              <FieldError
                                inputId="client-id"
                                message={getFieldErrorMessage(field.state.meta)}
                              />
                            )}
                        </div>
                      )}
                    />
                  ) : (
                    <div className="space-y-2">
                      <Label>{m['client_apps.form_client_id_label']()}</Label>
                      <p
                        className="text-sm font-mono bg-muted px-3 py-2 rounded-md"
                        data-testid="client-id-display"
                      >
                        {clientApp?.clientId}
                      </p>
                    </div>
                  )}
                  <form.Field
                    name="name"
                    children={(field) => (
                      <div className="space-y-2">
                        <Label htmlFor="app-name">{m['client_apps.form_name_label']()}</Label>
                        <Input
                          id="app-name"
                          value={field.state.value ?? ''}
                          onChange={(e) => field.handleChange(e.target.value)}
                          data-testid="client-app-name-input"
                          {...fieldErrorAriaProps(
                            'app-name',
                            hasFieldError(field.state.meta, form.state.isSubmitted)
                          )}
                        />
                        {(field.state.meta.isTouched || form.state.isSubmitted) &&
                          field.state.meta.errors.length > 0 && (
                            <FieldError
                              inputId="app-name"
                              message={getFieldErrorMessage(field.state.meta)}
                            />
                          )}
                      </div>
                    )}
                  />
                  <form.Field
                    name="description"
                    children={(field) => (
                      <div className="space-y-2">
                        <Label htmlFor="app-description">
                          {m['client_apps.form_description_label']()}
                        </Label>
                        <Textarea
                          id="app-description"
                          value={field.state.value ?? ''}
                          onChange={(e) => field.handleChange(e.target.value)}
                          rows={3}
                          placeholder={m['client_apps.form_description_placeholder']()}
                          data-testid="client-app-description-input"
                        />
                      </div>
                    )}
                  />
                </TabsContent>

                <TabsContent value="redirect-uris" className="mt-4">
                  <p>{m['eic.pureSaml']()}</p>
                  <form.Field
                    name="redirectUris"
                    children={(field) => (
                      <div className="space-y-2">
                        <RedirectUrisInput
                          value={transformToUriItems(field.state.value ?? [])}
                          onChange={(items) => field.handleChange(transformFromUriItems(items))}
                          label={m['client_apps.form_redirect_uris_label']()}
                          required
                          helpText={m['client_apps.form_redirect_uris_help']()}
                          dataTestId="redirect-uris-input"
                        />
                        {(field.state.meta.isTouched || form.state.isSubmitted) &&
                          field.state.meta.errors.length > 0 && (
                            <FieldError
                              inputId="redirect-uris"
                              message={getFieldErrorMessage(field.state.meta)}
                              errorTestId="redirect-uris-error"
                            />
                          )}
                      </div>
                    )}
                  />
                </TabsContent>

                <TabsContent value="security" className="space-y-4 mt-4">
                  {' '}
                  {!builtin && (
                    <>
                      {(['assignmentRequired', 'requireMfa'] as const).map((key) => (
                        <form.Field
                          key={key}
                          name={key}
                          children={(field) => (
                            <div className="flex items-center justify-between">
                              <Label htmlFor={'client-app-' + key}>
                                {key === 'assignmentRequired' ? m['eic.gate']() : m['eic.mfa']()}
                              </Label>
                              <Switch
                                id={'client-app-' + key}
                                checked={field.state.value ?? false}
                                onCheckedChange={field.handleChange}
                                data-testid={'client-app-' + key + '-switch'}
                              />
                            </div>
                          )}
                        />
                      ))}
                    </>
                  )}
                  <form.Field
                    name="enabled"
                    children={(field) => (
                      <div className="flex items-center justify-between">
                        <Label htmlFor="app-enabled">{m['client_apps.form_enabled_label']()}</Label>
                        <Switch
                          id="app-enabled"
                          checked={field.state.value ?? true}
                          onCheckedChange={field.handleChange}
                          data-testid="client-app-enabled-switch"
                        />
                      </div>
                    )}
                  />
                  <form.Field
                    name="browserRefreshAbsoluteTtlSeconds"
                    children={(field) => (
                      <div className="space-y-2">
                        <Label htmlFor="browser-refresh-ttl">
                          {m['client_apps.form_browser_refresh_ttl_label']()}
                        </Label>
                        <Input
                          id="browser-refresh-ttl"
                          type="number"
                          value={field.state.value ?? DEFAULT_BROWSER_REFRESH_TTL_SECONDS}
                          onChange={(e) => field.handleChange(Number(e.target.value))}
                          min={86400}
                          max={7776000}
                          placeholder={m['client_apps.form_browser_refresh_ttl_placeholder']()}
                          data-testid="browser-refresh-ttl-input"
                          {...fieldErrorAriaProps(
                            'browser-refresh-ttl',
                            hasFieldError(field.state.meta, form.state.isSubmitted)
                          )}
                        />
                        <div className="flex flex-wrap gap-1">
                          {BROWSER_REFRESH_TTL_PRESETS.map((preset) => (
                            <Button
                              key={preset.value}
                              type="button"
                              variant="outline"
                              size="sm"
                              className="h-7 text-xs"
                              onClick={() => field.handleChange(preset.value)}
                              data-testid={`browser-refresh-ttl-preset-${preset.label}`}
                            >
                              {preset.label}
                            </Button>
                          ))}
                        </div>
                        <p className="text-xs text-muted-foreground">
                          {m['client_apps.form_browser_refresh_ttl_help']()}
                        </p>
                        {(field.state.meta.isTouched || form.state.isSubmitted) &&
                          field.state.meta.errors.length > 0 && (
                            <FieldError
                              inputId="browser-refresh-ttl"
                              message={getFieldErrorMessage(field.state.meta)}
                            />
                          )}
                      </div>
                    )}
                  />
                  <form.Field
                    name="allowedOrigins"
                    children={(field) => (
                      <div className="space-y-2">
                        <RedirectUrisInput
                          value={transformToUriItems(field.state.value ?? [])}
                          onChange={(items) => field.handleChange(transformFromUriItems(items))}
                          label={m['client_apps.form_allowed_origins_label']()}
                          helpText={m['client_apps.form_allowed_origins_help']()}
                          placeholder="https://app.example.com"
                          dataTestId="allowed-origins-input"
                        />
                        {(field.state.meta.isTouched || form.state.isSubmitted) &&
                          field.state.meta.errors.length > 0 && (
                            <FieldError
                              inputId="allowed-origins"
                              message={getFieldErrorMessage(field.state.meta)}
                            />
                          )}
                      </div>
                    )}
                  />
                  <form.Field
                    name="deviceCodeGrantEnabled"
                    children={(field) => (
                      <div className="flex items-center justify-between">
                        <Label htmlFor="device-code-grant">
                          {m['client_apps.form_device_code_grant_label']()}
                        </Label>
                        <Switch
                          id="device-code-grant"
                          checked={field.state.value ?? false}
                          onCheckedChange={field.handleChange}
                          data-testid="device-code-grant-switch"
                        />
                      </div>
                    )}
                  />
                  <form.Field
                    name="turnstileEnabled"
                    children={(field) => (
                      <div className="flex items-center justify-between">
                        <div>
                          <Label htmlFor="app-turnstile-enabled">
                            {m['client_apps.form_turnstile_enabled_label']()}
                          </Label>
                          <p className="text-xs text-muted-foreground">
                            {m['client_apps.form_turnstile_enabled_hint']()}
                          </p>
                        </div>
                        <Switch
                          id="app-turnstile-enabled"
                          checked={field.state.value ?? false}
                          onCheckedChange={field.handleChange}
                          data-testid="client-app-turnstile-enabled-switch"
                        />
                      </div>
                    )}
                  />
                  <form.Subscribe
                    selector={(state) => state.values.turnstileEnabled}
                    children={(turnstileEnabled) =>
                      turnstileEnabled ? (
                        <>
                          <form.Field
                            name="turnstileSiteKey"
                            children={(field) => (
                              <div className="space-y-2">
                                <Label htmlFor="app-turnstile-site-key">
                                  {m['client_apps.form_turnstile_site_key_label']()}
                                </Label>
                                <Input
                                  id="app-turnstile-site-key"
                                  value={field.state.value ?? ''}
                                  onChange={(e) => field.handleChange(e.target.value)}
                                  placeholder={m[
                                    'client_apps.form_turnstile_site_key_placeholder'
                                  ]()}
                                  data-testid="client-app-turnstile-site-key-input"
                                  {...fieldErrorAriaProps(
                                    'app-turnstile-site-key',
                                    hasFieldError(field.state.meta, form.state.isSubmitted)
                                  )}
                                />
                                <p className="text-xs text-muted-foreground">
                                  {m['client_apps.form_turnstile_site_key_hint']()}
                                </p>
                                {(field.state.meta.isTouched || form.state.isSubmitted) &&
                                  field.state.meta.errors.length > 0 && (
                                    <FieldError
                                      inputId="app-turnstile-site-key"
                                      message={getFieldErrorMessage(field.state.meta)}
                                    />
                                  )}
                              </div>
                            )}
                          />

                          <form.Field
                            name="turnstileSecretKey"
                            children={(field) => (
                              <div className="space-y-2">
                                <Label htmlFor="app-turnstile-secret-key">
                                  {m['client_apps.form_turnstile_secret_key_label']()}
                                </Label>
                                <PasswordInput
                                  id="app-turnstile-secret-key"
                                  value={field.state.value ?? ''}
                                  onChange={(e) => field.handleChange(e.target.value)}
                                  placeholder={
                                    isCreate
                                      ? ''
                                      : m['client_apps.form_turnstile_secret_key_placeholder']()
                                  }
                                  data-testid="client-app-turnstile-secret-key-input"
                                  {...fieldErrorAriaProps(
                                    'app-turnstile-secret-key',
                                    hasFieldError(field.state.meta, form.state.isSubmitted)
                                  )}
                                />
                                <p className="text-xs text-muted-foreground">
                                  {isCreate
                                    ? m['client_apps.form_turnstile_secret_key_hint_create']()
                                    : m['client_apps.form_turnstile_secret_key_hint_edit']()}
                                </p>
                                {(field.state.meta.isTouched || form.state.isSubmitted) &&
                                  field.state.meta.errors.length > 0 && (
                                    <FieldError
                                      inputId="app-turnstile-secret-key"
                                      message={getFieldErrorMessage(field.state.meta)}
                                    />
                                  )}
                              </div>
                            )}
                          />
                        </>
                      ) : null
                    }
                  />
                  {!isCreate && (
                    <form.Field
                      name="regenerateSecret"
                      children={(field) => (
                        <div className="flex items-center justify-between pt-4 border-t">
                          <div>
                            <div className="flex items-center gap-1.5">
                              <Label htmlFor="regenerate-secret">
                                {m['client_apps.form_regenerate_secret_label']()}
                              </Label>
                              <TooltipProvider delayDuration={200}>
                                <Tooltip>
                                  <TooltipTrigger asChild>
                                    <span
                                      tabIndex={0}
                                      aria-label={m['client_apps.form_client_secret_tooltip']()}
                                      data-testid="client-secret-info-tooltip-trigger"
                                      className="inline-flex text-muted-foreground"
                                    >
                                      <Info className="h-4 w-4" />
                                    </span>
                                  </TooltipTrigger>
                                  <TooltipContent
                                    className="max-w-80"
                                    data-testid="client-secret-info-tooltip"
                                  >
                                    {m['client_apps.form_client_secret_tooltip']()}
                                  </TooltipContent>
                                </Tooltip>
                              </TooltipProvider>
                            </div>
                            <p className="text-xs text-muted-foreground">
                              {m['client_apps.form_regenerate_secret_hint']()}
                            </p>
                          </div>
                          <Switch
                            id="regenerate-secret"
                            checked={field.state.value ?? false}
                            onCheckedChange={field.handleChange}
                            data-testid="regenerate-secret-switch"
                          />
                        </div>
                      )}
                    />
                  )}
                  {/* Phone capabilities (US-SP-007): the number-read grant only
                  matters when an OIDC request carries the `phone` scope. */}
                  <div
                    className="space-y-4 pt-4 border-t"
                    data-testid="client-app-phone-policy-section"
                  >
                    <div className="space-y-1">
                      <h4 className="text-base font-medium">
                        {m['client_apps.phone_policy_section_title']()}
                      </h4>
                      <p className="text-xs text-muted-foreground">
                        {m['client_apps.phone_policy_section_description']()}
                      </p>
                    </div>

                    <form.Field
                      name="phonePolicy"
                      children={(field) => (
                        <div className="space-y-2">
                          <Label htmlFor="client-app-phone-policy">
                            {m['client_apps.form_phone_policy_label']()}
                          </Label>
                          <Select
                            value={field.state.value}
                            onValueChange={(value) =>
                              field.handleChange(value as PhonePolicyOption)
                            }
                          >
                            <SelectTrigger
                              id="client-app-phone-policy"
                              className="max-w-[260px]"
                              data-testid="client-app-phone-policy-select"
                            >
                              <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                              {PHONE_POLICY_OPTIONS.map((policy) => (
                                <SelectItem
                                  key={policy}
                                  value={policy}
                                  data-testid={`client-app-phone-policy-option-${policy}`}
                                >
                                  {phonePolicyLabel(policy)}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                          <p className="text-xs text-muted-foreground">
                            {m['client_apps.form_phone_policy_hint']()}
                          </p>
                        </div>
                      )}
                    />

                    <form.Field
                      name="allowPhoneRead"
                      children={(field) => (
                        <div className="flex items-center justify-between">
                          <div>
                            <Label htmlFor="client-app-allow-phone-read">
                              {m['client_apps.form_allow_phone_read_label']()}
                            </Label>
                            <p className="text-xs text-muted-foreground">
                              {m['client_apps.form_allow_phone_read_hint']()}
                            </p>
                          </div>
                          <Switch
                            id="client-app-allow-phone-read"
                            checked={field.state.value ?? false}
                            onCheckedChange={field.handleChange}
                            data-testid="client-app-allow-phone-read-switch"
                          />
                        </div>
                      )}
                    />

                    <form.Field
                      name="defaultLocale"
                      children={(field) => (
                        <div className="space-y-2">
                          <Label htmlFor="client-app-default-locale">
                            {m['client_apps.form_default_locale_label']()}
                          </Label>
                          <Input
                            id="client-app-default-locale"
                            value={field.state.value ?? ''}
                            onChange={(e) => field.handleChange(e.target.value)}
                            placeholder={m['client_apps.form_default_locale_placeholder']()}
                            data-testid="client-app-default-locale-input"
                            {...fieldErrorAriaProps(
                              'client-app-default-locale',
                              hasFieldError(field.state.meta, form.state.isSubmitted)
                            )}
                          />
                          <p className="text-xs text-muted-foreground">
                            {m['client_apps.form_default_locale_hint']()}
                          </p>
                          {(field.state.meta.isTouched || form.state.isSubmitted) &&
                            field.state.meta.errors.length > 0 && (
                              <FieldError
                                inputId="client-app-default-locale"
                                message={getFieldErrorMessage(field.state.meta)}
                              />
                            )}
                        </div>
                      )}
                    />
                  </div>
                </TabsContent>

                <TabsContent value="appearance" className="space-y-4 mt-4">
                  <form.Field
                    name="iconUrl"
                    children={(field) => (
                      <div className="space-y-2">
                        <Label htmlFor="icon-url">{m['client_apps.form_icon_url_label']()}</Label>
                        <Input
                          id="icon-url"
                          value={field.state.value ?? ''}
                          onChange={(e) => field.handleChange(e.target.value)}
                          placeholder={m['client_apps.form_icon_url_placeholder']()}
                          data-testid="icon-url-input"
                        />
                      </div>
                    )}
                  />
                </TabsContent>
              </fieldset>

              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  onClick={handleCancel}
                  data-testid="cancel-button"
                >
                  {m['client_apps.form_cancel']()}
                </Button>
                <Button
                  type="submit"
                  disabled={isSubmitting || !canManage}
                  data-testid="submit-button"
                >
                  {isSubmitting
                    ? isCreate
                      ? m['client_apps.form_creating']()
                      : m['client_apps.form_saving']()
                    : isCreate
                      ? m['client_apps.form_create']()
                      : m['client_apps.form_save_changes']()}
                </Button>
              </div>
            </form>
          </AppForm>
        )}
        {enterprise && (
          <>
            <TabsContent value="assignments">
              <ClientAppAssignmentsTab
                dirty={setDirty}
                clientAppId={clientApp.id}
                name={clientApp.name}
                security={security}
              />
            </TabsContent>
            <TabsContent value="saml-sp">
              <ClientAppSamlSpTab
                clientAppId={clientApp.id}
                canManage={canManage}
                dirty={setDirty}
              />
            </TabsContent>
            <TabsContent value="scim-outbound">
              <ClientAppScimOutboundTab
                clientAppId={clientApp.id}
                canManage={canManage}
                dirty={setDirty}
                assignmentRequired={restricted}
                security={security}
              />
            </TabsContent>
          </>
        )}
      </Tabs>
      {target && (
        <ConfirmDialog
          open
          title={m['eic.discard']()}
          description={m['eic.discardNote']()}
          confirmLabel={m['eic.confirm']()}
          cancelLabel={m['common.cancel']()}
          onOpenChange={() => setTarget('')}
          onConfirm={() => {
            setDirty(false)
            form.reset()
            setActiveTab(target)
            setTarget('')
          }}
        />
      )}
      {gate && (
        <ConfirmDialog
          open
          title={m['eic.gate']()}
          description={gate.name + ' · ' + m['eic.gateRisk']()}
          confirmLabel={m['eic.confirm']()}
          cancelLabel={m['common.cancel']()}
          onOpenChange={() => setGate(null)}
          onConfirm={() => {
            gateConfirmedRef.current = true
            setGate(null)
            void form.handleSubmit()
          }}
        />
      )}

      {createdSecret && (
        <ClientSecretResultDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setCreatedSecret(null)
              navigate({ to: clientAppsPath })
            }
          }}
          clientSecret={createdSecret}
          dataTestId="client-app-secret-dialog"
          secretTestId="client-app-secret-value"
          copyTestId="client-app-secret-copy"
        />
      )}

      {pendingRegenerateSubmit && (
        <RegenerateSecretDialog
          open
          clientAppName={pendingRegenerateSubmit.name}
          onOpenChange={(open) => {
            if (!open) setPendingRegenerateSubmit(null)
          }}
          onConfirm={() => {
            const value = pendingRegenerateSubmit
            setPendingRegenerateSubmit(null)
            if (value) void mutate(value).catch(() => {})
          }}
        />
      )}

      <UnsavedChangesGuardDialog blocker={unsavedChangesBlocker} />
    </div>
  )
}
