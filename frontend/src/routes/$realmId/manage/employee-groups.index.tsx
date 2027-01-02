import { createFileRoute } from '@tanstack/react-router'
import { EmployeeGroupsPage } from '@/components/users/employee-groups-page'
import { employeeGroupsSearchSchema } from '@/lib/schemas/search-params'
export const Route = createFileRoute('/$realmId/manage/employee-groups/')({
  component: EmployeeGroupsPage,
  validateSearch: (search) => employeeGroupsSearchSchema.parse(search),
})
