import { createFileRoute } from '@tanstack/react-router'
import { transactionBucketSearchSchema } from '@/lib/schemas/points-forms'
import { UserPointsWrapper } from '@/routes/$realmId/user/points'
import { userFeatureGuard } from '@/lib/user-feature-guard'
import { isPointsEntryVisible } from '@/lib/points-entry'

export const Route = createFileRoute('/user/points')({
  // Entry = wallet OR purchasable packs (see $realmId twin for the rationale).
  beforeLoad: userFeatureGuard((f) => isPointsEntryVisible(f.user)),
  validateSearch: transactionBucketSearchSchema,
  component: UserPointsWrapper,
})
