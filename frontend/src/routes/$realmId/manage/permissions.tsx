import { createFileRoute } from '@tanstack/react-router'
import { AccessControlPage } from '@/components/roles/access-control-page'

export const Route = createFileRoute('/$realmId/manage/permissions')({
  component: PermissionsPage,
})

export function PermissionsPage() {
  return <AccessControlPage activeTab="permissions" />
}
