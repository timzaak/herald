import { useMemo, useState, type ReactNode } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { useQuery } from '@tanstack/react-query'
import { toast } from 'sonner'
import { ArrowLeft } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Card, CardContent } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Label } from '@/components/ui/label'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { RoleSelector } from '@/components/shared/role-selector'
import { PointDistributionRuleEditor } from '@/components/billing/point-distribution-rule-editor'
import { formatProviderName } from '@/components/billing/format-provider-name'
import { pointRuleTriggersForBillingType } from '@/components/billing/provider-product-info'
import { creditBucketsListQueryOptions, adminRolesQueryOptions } from '@/data/query-options'
import {
  useCreateEntitlementMapping,
  isCreateMappingDuplicateError,
  isCreateMappingConfigError,
} from '@/data/entitlement-mapping-mutations'
import {
  createEntitlementMappingSchema,
  getCreateEntitlementMappingDefaults,
  majorUnitsToMinor,
  type CreateEntitlementMappingFormData,
} from '@/lib/schemas/create-entitlement-mapping'
import {
  PAYMENT_PROVIDERS,
  BILLING_PERIODS,
  providerAllowsRecurringBilling,
  providerRequiresManualPrice,
  providerShowsExternalPriceId,
} from '@/lib/billing-constants'
import { realmPath, useResolvedRealmContext } from '@/lib/realm-routing'
import type { CreateEntitlementMappingRequest } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'

interface CreateEntitlementMappingPageProps {
  realmId: string
  canManagePoints: boolean
  canManageRoles: boolean
}

/** Local field scaffolding; the useState-driven form can't reuse the shared field wrappers. */
function Field({
  label,
  htmlFor,
  required = false,
  error,
  children,
}: {
  label: string
  htmlFor?: string
  required?: boolean
  error?: string
  children: ReactNode
}) {
  return (
    <div className="space-y-1.5">
      <Label htmlFor={htmlFor}>
        {label}
        {required && <span className="ml-0.5 text-destructive">*</span>}
      </Label>
      {children}
      {error && (
        <p className="text-xs text-destructive" role="alert">
          {error}
        </p>
      )}
    </div>
  )
}

export function CreateEntitlementMappingPage({
  realmId,
  canManagePoints,
  canManageRoles,
}: CreateEntitlementMappingPageProps) {
  const navigate = useNavigate()
  const realmContext = useResolvedRealmContext()
  const mappingsPath = realmPath(
    { ...realmContext, realmId },
    '/manage/billing/entitlement-mappings'
  )

  const createMutation = useCreateEntitlementMapping(realmId)

  const [values, setValues] = useState<CreateEntitlementMappingFormData>(
    getCreateEntitlementMappingDefaults
  )
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({})
  const [submitError, setSubmitError] = useState<string | null>(null)

  const { data: buckets } = useQuery(creditBucketsListQueryOptions(realmId))
  const { data: roles } = useQuery({ ...adminRolesQueryOptions(realmId), enabled: canManageRoles })
  const assignableRoles = useMemo(() => (roles ?? []).filter((r) => !r.isBuiltin), [roles])

  const isRecurring = values.billingType === 'recurring'
  const isOneTime = values.billingType === 'one_time'
  const isNonRenewing = values.billingType === 'non_renewing'
  // Provider-scoped rules: WeChat prices by hand (no catalog) and cannot be recurring.
  const isWechat = providerRequiresManualPrice(values.paymentProvider)
  const showExternalPriceId = providerShowsExternalPriceId(values.paymentProvider)
  const canBeRecurring = providerAllowsRecurringBilling(values.paymentProvider)

  const update = <K extends keyof CreateEntitlementMappingFormData>(
    key: K,
    next: CreateEntitlementMappingFormData[K]
  ) => {
    setValues((prev) => ({ ...prev, [key]: next }))
    setFieldErrors((prev) => {
      if (!prev[key as string]) return prev
      const { [key as string]: _removed, ...rest } = prev
      return rest
    })
  }

  // Provider switch invalidates provider-scoped selections (recurring, stale manual price).
  const updateProvider = (provider: string) => {
    setValues((prev) => ({
      ...prev,
      paymentProvider: provider,
      ...(providerRequiresManualPrice(provider) ? {} : { priceYuan: '', currency: 'CNY' }),
      ...(!providerAllowsRecurringBilling(provider) && prev.billingType === 'recurring'
        ? { billingType: '', billingPeriod: null }
        : {}),
    }))
    setFieldErrors({})
  }

  const handleSubmit = () => {
    const parsed = createEntitlementMappingSchema.safeParse(values)
    if (!parsed.success) {
      const errors: Record<string, string> = {}
      for (const issue of parsed.error.issues) {
        const path = issue.path[0]
        if (typeof path === 'string' && !errors[path]) {
          errors[path] = issue.message
        }
      }
      setFieldErrors(errors)
      return
    }

    const v = parsed.data
    const isWechat = providerRequiresManualPrice(v.paymentProvider)
    const body: CreateEntitlementMappingRequest = {
      paymentProvider: v.paymentProvider,
      externalProductId: v.externalProductId,
      entitlementKey: v.entitlementKey,
      billingType: v.billingType as 'recurring' | 'one_time' | 'non_renewing',
      externalPriceId: v.externalPriceId ? v.externalPriceId : null,
      billingPeriod: isRecurring ? (v.billingPeriod ?? null) : null,
      serviceDurationDays: isNonRenewing ? (v.serviceDurationDays ?? null) : null,
      // Schema superRefine guarantees valid price/currency here; no fallback — a broken guarantee fails loud at the backend.
      ...(isWechat ? { price: majorUnitsToMinor(v.priceYuan)!, currency: v.currency! } : {}),
      ...(canManagePoints ? { pointRules: v.pointRules } : {}),
      grantedRoleIds: canManageRoles ? v.grantedRoleIds : [],
      enabled: v.enabled,
    }

    createMutation.mutate(body, {
      onSuccess: (created) => {
        toast.success(m['billing.create_mapping_success']())
        navigate({
          to: mappingsPath,
          ...(created?.id ? { search: { mappingId: created.id } } : {}),
        })
      },
      onError: (error) => {
        // 409 duplicate: the only fix is editing the inputs; surface inline + toast.
        if (isCreateMappingDuplicateError(error)) {
          const msg = m['billing.create_mapping_duplicate']()
          setSubmitError(msg)
          toast.error(msg)
          return
        }
        if (isCreateMappingConfigError(error)) {
          const msg = m['billing.create_mapping_config_error']()
          setSubmitError(msg)
          toast.error(msg)
          return
        }
        // Other errors are toasted by the mutation's generic onError; inline too for visibility.
        setSubmitError(m['billing.create_mapping_failed']())
      },
    })
  }

  return (
    <div className="space-y-6" data-testid="create-entitlement-mapping-page">
      <div className="flex items-center gap-4">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => navigate({ to: mappingsPath })}
          data-testid="create-mapping-back-button"
        >
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div>
          <h1 className="text-2xl font-bold" data-testid="create-mapping-page-title">
            {m['billing.create_mapping_title']()}
          </h1>
          <p className="text-muted-foreground text-sm">
            {m['billing.create_mapping_description']()}
          </p>
        </div>
      </div>

      <Card>
        <CardContent className="space-y-4 pt-6">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <Field
              label={m['billing.create_mapping_provider']()}
              htmlFor="create-mapping-provider"
              required
              error={fieldErrors.paymentProvider}
            >
              <Select value={values.paymentProvider ?? ''} onValueChange={updateProvider}>
                <SelectTrigger
                  id="create-mapping-provider"
                  data-testid="create-mapping-provider-select"
                >
                  <SelectValue placeholder={m['billing.create_mapping_provider_placeholder']()} />
                </SelectTrigger>
                <SelectContent>
                  {Object.values(PAYMENT_PROVIDERS).map((p) => (
                    <SelectItem key={p} value={p}>
                      {formatProviderName(p)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>

            <Field
              label={
                isWechat
                  ? m['billing.create_mapping_external_product_id_wechat']()
                  : m['billing.create_mapping_external_product_id']()
              }
              htmlFor="create-mapping-external-product-id"
              required
              error={fieldErrors.externalProductId}
            >
              <Input
                id="create-mapping-external-product-id"
                value={values.externalProductId}
                onChange={(e) => update('externalProductId', e.target.value)}
                data-testid="create-mapping-external-product-id-input"
              />
              <p className="text-xs text-muted-foreground">
                {isWechat
                  ? m['billing.create_mapping_external_product_id_wechat_hint']()
                  : m['billing.create_mapping_external_product_id_hint']()}
              </p>
            </Field>

            {/* Catalog providers only (Stripe/Creem); IAP/WeChat ids have no price-id counterpart. */}
            {showExternalPriceId && (
              <Field
                label={m['billing.create_mapping_external_price_id']()}
                htmlFor="create-mapping-external-price-id"
              >
                <Input
                  id="create-mapping-external-price-id"
                  value={values.externalPriceId ?? ''}
                  onChange={(e) =>
                    update('externalPriceId', e.target.value === '' ? null : e.target.value)
                  }
                  data-testid="create-mapping-external-price-id-input"
                />
              </Field>
            )}

            {isWechat && (
              <>
                <Field
                  label={m['billing.create_mapping_price_label']()}
                  htmlFor="create-mapping-price"
                  required
                  error={fieldErrors.priceYuan}
                >
                  <Input
                    id="create-mapping-price"
                    inputMode="decimal"
                    placeholder="19.9"
                    value={values.priceYuan ?? ''}
                    onChange={(e) => update('priceYuan', e.target.value)}
                    data-testid="create-mapping-price-input"
                  />
                  <p className="text-xs text-muted-foreground">
                    {m['billing.create_mapping_price_hint']()}
                  </p>
                </Field>
                <Field
                  label={m['billing.create_mapping_currency_label']()}
                  htmlFor="create-mapping-currency"
                  required
                  error={fieldErrors.currency}
                >
                  <Input
                    id="create-mapping-currency"
                    value={values.currency ?? ''}
                    onChange={(e) => update('currency', e.target.value.toUpperCase())}
                    data-testid="create-mapping-currency-input"
                  />
                </Field>
              </>
            )}

            <Field
              label={m['billing.create_mapping_entitlement_key']()}
              htmlFor="create-mapping-entitlement-key"
              required
              error={fieldErrors.entitlementKey}
            >
              <Input
                id="create-mapping-entitlement-key"
                value={values.entitlementKey}
                onChange={(e) => update('entitlementKey', e.target.value)}
                data-testid="create-mapping-entitlement-key-input"
              />
            </Field>

            <Field
              label={m['billing.create_mapping_billing_type']()}
              htmlFor="create-mapping-billing-type"
              required
              error={fieldErrors.billingType}
            >
              <Select
                value={values.billingType ?? ''}
                onValueChange={(v) =>
                  update('billingType', v as 'recurring' | 'one_time' | 'non_renewing')
                }
              >
                <SelectTrigger
                  id="create-mapping-billing-type"
                  data-testid="create-mapping-billing-type-select"
                >
                  <SelectValue
                    placeholder={m['billing.create_mapping_billing_type_placeholder']()}
                  />
                </SelectTrigger>
                <SelectContent>
                  {canBeRecurring && (
                    <SelectItem value="recurring">
                      {m['billing.billing_type_recurring']()}
                    </SelectItem>
                  )}
                  <SelectItem value="one_time">{m['billing.billing_type_one_time']()}</SelectItem>
                  <SelectItem value="non_renewing">
                    {m['billing.billing_type_non_renewing']()}
                  </SelectItem>
                </SelectContent>
              </Select>
            </Field>

            {isRecurring && (
              <Field
                label={m['billing.create_mapping_billing_period']()}
                htmlFor="create-mapping-billing-period"
                required
                error={fieldErrors.billingPeriod}
              >
                <Select
                  value={values.billingPeriod ?? ''}
                  onValueChange={(v) => update('billingPeriod', v)}
                >
                  <SelectTrigger
                    id="create-mapping-billing-period"
                    data-testid="create-mapping-billing-period-select"
                  >
                    <SelectValue
                      placeholder={m['billing.create_mapping_billing_period_placeholder']()}
                    />
                  </SelectTrigger>
                  <SelectContent>
                    {Object.values(BILLING_PERIODS).map((p) => (
                      <SelectItem key={p} value={p}>
                        {p === BILLING_PERIODS.MONTHLY
                          ? m['billing.billing_period_month']()
                          : m['billing.billing_period_year']()}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
            )}

            {isNonRenewing && (
              <Field
                label={m['billing.create_mapping_service_duration_days']()}
                htmlFor="create-mapping-service-duration-days"
                required
                error={fieldErrors.serviceDurationDays}
              >
                <Input
                  id="create-mapping-service-duration-days"
                  type="number"
                  min={1}
                  value={values.serviceDurationDays ?? ''}
                  onChange={(e) =>
                    update(
                      'serviceDurationDays',
                      e.target.value === '' ? null : Number(e.target.value)
                    )
                  }
                  data-testid="create-mapping-service-duration-days-input"
                />
              </Field>
            )}

            {canManageRoles && (
              <div className="space-y-1.5 sm:col-span-2" data-testid="create-mapping-granted-roles">
                <Label>{m['billing.create_mapping_granted_roles']()}</Label>
                <RoleSelector
                  roles={assignableRoles}
                  selectedRoleIds={values.grantedRoleIds ?? []}
                  onChange={(ids) => update('grantedRoleIds', ids)}
                  placeholder={m['billing.help_granted_roles']()}
                />
              </div>
            )}

            {canManagePoints && values.billingType && (
              <div className="space-y-2 sm:col-span-2">
                <Label>{m['billing.catalog_points']()}</Label>
                <PointDistributionRuleEditor
                  value={values.pointRules}
                  onChange={(pointRules) => update('pointRules', pointRules)}
                  buckets={buckets ?? []}
                  triggers={pointRuleTriggersForBillingType(values.billingType)}
                  allowQuota={!isOneTime}
                />
              </div>
            )}
          </div>

          {isWechat && (
            <div
              className="rounded-md border bg-muted/40 px-3 py-2 text-xs text-muted-foreground"
              data-testid="create-mapping-wechat-notice"
            >
              {m['billing.create_mapping_wechat_notice']()}
            </div>
          )}

          <div className="flex items-center justify-between gap-3 rounded-md border p-3">
            <Label htmlFor="create-mapping-enabled">
              {m['billing.catalog_enable_on_create']()}
            </Label>
            <Switch
              id="create-mapping-enabled"
              data-testid="create-mapping-enabled"
              checked={values.enabled ?? false}
              onCheckedChange={(enabled) => update('enabled', enabled)}
              disabled={createMutation.isPending}
            />
          </div>

          {submitError && (
            <p
              className="text-sm text-destructive"
              role="alert"
              data-testid="create-mapping-submit-error"
            >
              {submitError}
            </p>
          )}

          <div className="flex justify-end gap-2 border-t pt-4">
            <Button
              variant="outline"
              onClick={() => navigate({ to: mappingsPath })}
              data-testid="create-mapping-cancel-button"
            >
              {m['billing.create_mapping_cancel']()}
            </Button>
            <Button
              onClick={handleSubmit}
              disabled={createMutation.isPending}
              data-testid="create-mapping-submit-button"
            >
              {createMutation.isPending
                ? m['billing.create_mapping_submitting']()
                : m['billing.create_mapping_submit']()}
            </Button>
          </div>
        </CardContent>
      </Card>
    </div>
  )
}
