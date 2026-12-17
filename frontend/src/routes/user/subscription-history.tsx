import { purchaseHistorySearchSchema } from '@/lib/schemas/search-params'
import { createFileRoute } from '@tanstack/react-router'
import { PurchaseRecordsRoute } from '@/routes/$realmId/user/subscription-history'
import { userFeatureGuard } from '@/lib/user-feature-guard'
import { canViewPurchases } from '@/lib/points-entry'

export const Route = createFileRoute('/user/subscription-history')({
  beforeLoad: userFeatureGuard((f) => canViewPurchases(f.user)),
  validateSearch: purchaseHistorySearchSchema,
  component: PurchaseRecordsRoute,
})
