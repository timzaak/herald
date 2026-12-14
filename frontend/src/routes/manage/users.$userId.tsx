import { createFileRoute } from '@tanstack/react-router'
import { UserDetailPage } from '@/components/users/user-detail-page'

export const Route = createFileRoute('/manage/users/$userId')({
  component: UserDetailPage,
})
