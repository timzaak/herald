import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { RetryAlert, SpinnerFallback } from '@/components/shared'
import { usePaymentProviderQueries } from '@/components/billing/use-payment-provider-queries'
import { parseCreemConfig } from '@/lib/creem-config-utils'
import type { CreemConfigForm } from '@/lib/schemas/creem-config'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const CreemConfigFormPage = lazy(() =>
  import('@/components/billing/CreemConfigForm').then((m) => ({ default: m.CreemConfigFormPage }))
)

export const Route = createFileRoute('/$realmId/manage/billing/payment-providers/creem')({
  component: CreemConfigRoute,
})

export function CreemConfigRoute() {
  const realmId = useResolvedRealmId()
  const { mode, isLoading, isError, configData, isConfigError, retry } = usePaymentProviderQueries({
    realmId,
    platform: 'creem',
    configQueryKey: ['creem-config', realmId],
    parseConfig: parseCreemConfig,
  })

  const initialValues: Partial<CreemConfigForm> | undefined =
    mode === 'edit' && configData
      ? {
          apiKey: '',
          timeout: configData.timeout,
          webhookSecret: '',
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
      <CreemConfigFormPage realmId={realmId} mode={mode} initialValues={initialValues} />
    </Suspense>
  )
}
