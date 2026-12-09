import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { AccessDenied, SpinnerFallback } from '@/components/shared'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const WebhookSubscriptionFormPage = lazy(() =>
  import('@/components/webhooks/webhook-subscription-form-page').then((m) => ({
    default: m.WebhookSubscriptionFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/webhooks/new')({
  component: NewWebhookPage,
})

export function NewWebhookPage() {
  const realmId = useResolvedRealmId()
  const { hasPermission } = usePermission()

  // The form is a management surface: creating a subscription needs
  // `webhooks.manage` (the list hides its Add button without it), so a
  // direct visit without view+manage gets the notice instead of a form
  // whose every save would only 403.
  if (!hasPermission(PERMISSION.WEBHOOKS_VIEW) || !hasPermission(PERMISSION.WEBHOOKS_MANAGE)) {
    return <AccessDenied message={m['webhooks.access_denied']()} />
  }

  return (
    <div className="container mx-auto max-w-4xl px-6 py-6">
      <Suspense fallback={<SpinnerFallback dataTestId="webhook-form-loading" />}>
        <WebhookSubscriptionFormPage mode="create" realmId={realmId} />
      </Suspense>
    </div>
  )
}
