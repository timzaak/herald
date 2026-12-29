import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { RetryAlert, SpinnerFallback } from '@/components/shared'
import { usePaymentProviderQueries } from '@/components/billing/use-payment-provider-queries'
import { parseStripeConfig } from '@/lib/stripe-config-utils'
import type { StripeConfigForm } from '@/lib/schemas/stripe-config'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const StripeConfigFormPage = lazy(() =>
  import('@/components/billing/StripeConfigForm').then((m) => ({ default: m.StripeConfigFormPage }))
)

export const Route = createFileRoute('/$realmId/manage/billing/payment-providers/stripe')({
  component: StripeConfigRoute,
})

export function StripeConfigRoute() {
  const realmId = useResolvedRealmId()
  const { mode, isLoading, isError, configData, isConfigError, retry } = usePaymentProviderQueries({
    realmId,
    platform: 'stripe',
    configQueryKey: ['stripe-config', realmId],
    parseConfig: parseStripeConfig,
  })

  const initialValues: Partial<StripeConfigForm> | undefined =
    mode === 'edit' && configData
      ? {
          publishableKey: configData.publishableKey,
          secretKey: '',
          webhookSecret: '',
          asyncPointsStrategy: configData.asyncPointsStrategy,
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
      <StripeConfigFormPage realmId={realmId} mode={mode} initialValues={initialValues} />
    </Suspense>
  )
}
