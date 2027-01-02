import { createFileRoute } from '@tanstack/react-router'
import { EmployeeGroupDetailPage } from '@/components/users/employee-group-detail-page'
import { employeeGroupDetailSearchSchema } from '@/lib/schemas/search-params'
export const Route = createFileRoute('/$realmId/manage/employee-groups/$groupId')({
  component: EmployeeGroupDetailPage,
  validateSearch: (search) => employeeGroupDetailSearchSchema.parse(search),
})
