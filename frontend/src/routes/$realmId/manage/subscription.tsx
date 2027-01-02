import { createFileRoute, Navigate, redirect } from '@tanstack/react-router'
import { useResolvedRealmId } from '@/lib/realm-routing'

// Legacy path shim: /$realmId/manage/subscription → the subscriptions list.
export const Route = createFileRoute('/$realmId/manage/subscription')({
  beforeLoad: ({ params }) => {
    throw redirect({
      to: '/$realmId/manage/billing/subscriptions',
      params: { realmId: params.realmId },
      replace: true,
    })
  },
})

// Only rendered by the prefix-less custom-domain mirror (routes/manage/subscription.tsx).
export function SubscriptionRoute() {
  const realmId = useResolvedRealmId()
  return <Navigate to="/$realmId/manage/billing/subscriptions" params={{ realmId }} replace />
}
