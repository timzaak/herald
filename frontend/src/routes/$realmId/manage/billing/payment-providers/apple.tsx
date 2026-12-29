import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { RetryAlert, SpinnerFallback } from '@/components/shared'
import { usePaymentProviderQueries } from '@/components/billing/use-payment-provider-queries'
import { parseAppleConfig } from '@/lib/apple-config-utils'
import type { AppleIapConfigForm } from '@/lib/schemas/apple-config'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const AppleIapConfigFormPage = lazy(() =>
  import('@/components/billing/AppleIapConfigForm').then((m) => ({
    default: m.AppleIapConfigFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/billing/payment-providers/apple')({
  component: AppleConfigRoute,
})

export function AppleConfigRoute() {
  const realmId = useResolvedRealmId()
  const { mode, isLoading, isError, configData, isConfigError, retry } = usePaymentProviderQueries({
    realmId,
    platform: 'apple',
    configQueryKey: ['apple-config', realmId],
    parseConfig: parseAppleConfig,
  })

  const initialValues: Partial<AppleIapConfigForm> | undefined =
    mode === 'edit' && configData
      ? {
          bundleId: configData.bundleId,
          issuerId: configData.issuerId,
          keyId: configData.keyId,
          // Sensitive: leave blank on edit so it can be retained.
          privateKeyP8: '',
          environment: configData.environment,
        }
      : undefined

  if (isLoading) {
    return <SpinnerFallback />
  }

  if (isError || isConfigError) {
    return <RetryAlert message={m['billing.providers_load_failed']()} onRetry={retry} />
  }

  return (
    <Suspense fallback={<SpinnerFallback />}>
      <AppleIapConfigFormPage realmId={realmId} mode={mode} initialValues={initialValues} />
    </Suspense>
  )
}
