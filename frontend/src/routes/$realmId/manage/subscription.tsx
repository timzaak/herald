import { createFileRoute, Navigate } from '@tanstack/react-router'
import { useResolvedRealmId } from '@/lib/realm-routing'

export const Route = createFileRoute('/$realmId/manage/subscription')({
  component: SubscriptionRoute,
})

export function SubscriptionRoute() {
  const realmId = useResolvedRealmId()
  return <Navigate to="/$realmId/manage/billing/subscriptions" params={{ realmId }} replace />
}
