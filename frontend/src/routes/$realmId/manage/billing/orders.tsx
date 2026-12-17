import { createFileRoute } from '@tanstack/react-router'
import { manageFeatureGuard } from '@/lib/manage-feature-guard'
import { OrdersPage } from '@/components/billing/orders-page'
import { orderSearchSchema } from '@/lib/schemas/search-params'

export const Route = createFileRoute('/$realmId/manage/billing/orders')({
  beforeLoad: manageFeatureGuard((f) => f.admin.billingVisible),
  validateSearch: orderSearchSchema,
  component: OrdersPage,
})
