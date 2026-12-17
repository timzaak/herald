import { createFileRoute } from '@tanstack/react-router'
import { canBrowseProducts } from '@/lib/points-entry'
import { purchasePointsSearchSchema } from '@/lib/schemas/search-params'
import { PurchasePointsRoute } from '@/routes/$realmId/user/purchase-points'
import { userFeatureGuard } from '@/lib/user-feature-guard'

export const Route = createFileRoute('/user/purchase-points')({
  beforeLoad: userFeatureGuard((f) => canBrowseProducts(f.user), '/user/points'),
  validateSearch: purchasePointsSearchSchema,
  component: PurchasePointsRoute,
})
