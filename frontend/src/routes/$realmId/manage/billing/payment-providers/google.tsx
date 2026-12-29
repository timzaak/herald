import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { RetryAlert, SpinnerFallback } from '@/components/shared'
import { usePaymentProviderQueries } from '@/components/billing/use-payment-provider-queries'
import { parseGoogleConfig } from '@/lib/google-config-utils'
import type { GooglePlayConfigForm } from '@/lib/schemas/google-config'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const GooglePlayConfigFormPage = lazy(() =>
  import('@/components/billing/GooglePlayConfigForm').then((m) => ({
    default: m.GooglePlayConfigFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/billing/payment-providers/google')({
  component: GoogleConfigRoute,
})

export function GoogleConfigRoute() {
  const realmId = useResolvedRealmId()
  const { mode, isLoading, isError, configData, isConfigError, retry } = usePaymentProviderQueries({
    realmId,
    platform: 'google',
    configQueryKey: ['google-config', realmId],
    parseConfig: parseGoogleConfig,
  })

  const initialValues: Partial<GooglePlayConfigForm> | undefined =
    mode === 'edit' && configData
      ? {
          packageName: configData.packageName,
          serviceAccountJson: '',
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
      <GooglePlayConfigFormPage realmId={realmId} mode={mode} initialValues={initialValues} />
    </Suspense>
  )
}
