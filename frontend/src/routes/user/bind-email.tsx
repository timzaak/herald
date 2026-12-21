import { createFileRoute } from '@tanstack/react-router'
import { BindEmailPage } from '@/routes/$realmId/user/bind-email'

export const Route = createFileRoute('/user/bind-email')({
  component: BindEmailPage,
})
