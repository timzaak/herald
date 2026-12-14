import { createFileRoute } from '@tanstack/react-router'
import { PurchaseRecordsRoute } from '@/routes/$realmId/user/subscription-history'
import { userFeatureGuard } from '@/lib/user-feature-guard'
import { isPointsEntryVisible } from '@/lib/points-entry'

export const Route = createFileRoute('/user/subscription-history')({
  // Entry = wallet OR purchasable packs (see $realmId twin for the rationale).
  beforeLoad: userFeatureGuard((f) => isPointsEntryVisible(f.user)),
  component: PurchaseRecordsRoute,
})
