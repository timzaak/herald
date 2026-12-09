import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { AccessDenied, SpinnerFallback } from '@/components/shared'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const WebhookSecretRevealPage = lazy(() =>
  import('@/components/webhooks/webhook-secret-reveal-page').then((m) => ({
    default: m.WebhookSecretRevealPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/webhooks/reveal')({
  component: RevealWebhookSecretPage,
})

export function RevealWebhookSecretPage() {
  const realmId = useResolvedRealmId()
  const { hasPermission } = usePermission()

  // Same gate as the list page for a direct visit without `webhooks.view`.
  if (!hasPermission(PERMISSION.WEBHOOKS_VIEW)) {
    return <AccessDenied message={m['webhooks.access_denied']()} />
  }

  return (
    <div className="container mx-auto max-w-4xl px-6 py-6">
      <Suspense fallback={<SpinnerFallback dataTestId="webhook-reveal-loading" />}>
        <WebhookSecretRevealPage realmId={realmId} />
      </Suspense>
    </div>
  )
}
