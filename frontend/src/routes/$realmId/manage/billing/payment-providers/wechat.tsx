import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { RetryAlert, SpinnerFallback } from '@/components/shared'
import { usePaymentProviderQueries } from '@/components/billing/use-payment-provider-queries'
import { parseWechatConfig } from '@/lib/wechat-config-utils'
import type { WechatConfigForm } from '@/lib/schemas/wechat-config'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const WechatConfigFormPage = lazy(() =>
  import('@/components/billing/WechatConfigForm').then((m) => ({
    default: m.WechatConfigFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/billing/payment-providers/wechat')({
  component: WechatConfigRoute,
})

export function WechatConfigRoute() {
  const realmId = useResolvedRealmId()
  const { mode, isLoading, isError, configData, isConfigError, retry } = usePaymentProviderQueries({
    realmId,
    platform: 'wechat',
    configQueryKey: ['wechat-config', realmId],
    parseConfig: parseWechatConfig,
  })

  const initialValues: Partial<WechatConfigForm> | undefined =
    mode === 'edit' && configData
      ? {
          appId: configData.appId,
          mchId: configData.mchId,
          serialNo: configData.serialNo,
          notifyUrl: configData.notifyUrl,
          platformPublicKey: configData.platformPublicKey,
          privateKey: '',
          v3Key: '',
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
      <WechatConfigFormPage realmId={realmId} mode={mode} initialValues={initialValues} />
    </Suspense>
  )
}
