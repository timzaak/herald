import { createFileRoute } from '@tanstack/react-router'
import { AccessControlPage } from '@/components/roles/access-control-page'

export const Route = createFileRoute('/$realmId/manage/roles')({
  component: RolesPage,
})

export function RolesPage() {
  return <AccessControlPage activeTab="roles" />
}
