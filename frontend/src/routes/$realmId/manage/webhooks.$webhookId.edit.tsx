import { createFileRoute } from '@tanstack/react-router'
import { useSuspenseQuery } from '@tanstack/react-query'
import { lazy, Suspense } from 'react'
import { AccessDenied, SpinnerFallback } from '@/components/shared'
import { webhookQueryOptions } from '@/data/query-options'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { useLastPathSegment, useResolvedRealmId } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

const WebhookSubscriptionFormPage = lazy(() =>
  import('@/components/webhooks/webhook-subscription-form-page').then((m) => ({
    default: m.WebhookSubscriptionFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/webhooks/$webhookId/edit')({
  component: EditWebhookPage,
})

export function EditWebhookPage() {
  const realmId = useResolvedRealmId()
  const webhookId = useLastPathSegment(1)
  const { hasPermission } = usePermission()

  // Gate before the suspense query and require view+manage: without view
  // the fetch itself is a 403, and without manage every save would only 403
  // — answer with the list page's notice rather than an error boundary.
  if (!hasPermission(PERMISSION.WEBHOOKS_VIEW) || !hasPermission(PERMISSION.WEBHOOKS_MANAGE)) {
    return <AccessDenied message={m['webhooks.access_denied']()} />
  }

  return <EditWebhookContent realmId={realmId} webhookId={webhookId} />
}

function EditWebhookContent({ realmId, webhookId }: { realmId: string; webhookId: string }) {
  const { data: webhook } = useSuspenseQuery(webhookQueryOptions(realmId, webhookId))

  return (
    <div className="container mx-auto max-w-4xl px-6 py-6">
      <Suspense fallback={<SpinnerFallback dataTestId="webhook-form-loading" />}>
        <WebhookSubscriptionFormPage mode="edit" realmId={realmId} webhook={webhook} />
      </Suspense>
    </div>
  )
}
