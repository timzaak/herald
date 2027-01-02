import { createFileRoute } from '@tanstack/react-router'
import { UserPortalAppsPage } from '@/components/profile/user-portal-apps-page'
export const Route = createFileRoute('/$realmId/user/apps')({ component: UserPortalAppsPage })
