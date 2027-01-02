import { createFileRoute } from '@tanstack/react-router'
import { lazy, Suspense } from 'react'
import { Loader2 } from 'lucide-react'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { usePermission } from '@/hooks/use-permission'
import { AccessDenied } from '@/components/shared'
import { PERMISSION } from '@/lib/constants/auth-constants'

const ClientAppFormPage = lazy(() =>
  import('@/components/client-apps/client-app-form-page').then((m) => ({
    default: m.ClientAppFormPage,
  }))
)

export const Route = createFileRoute('/$realmId/manage/client-apps/new')({
  component: NewClientAppPage,
})

export function NewClientAppPage() {
  const realmId = useResolvedRealmId()
  const { hasPermission } = usePermission()
  if (!hasPermission(PERMISSION.CLIENTS_VIEW)) return <AccessDenied />

  return (
    <div className="container max-w-4xl mx-auto py-6 px-6">
      <Suspense
        fallback={
          <div
            className="flex items-center justify-center py-12"
            data-testid="client-app-form-loading"
          >
            <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
          </div>
        }
      >
        <ClientAppFormPage
          mode="create"
          realmId={realmId}
          canManage={hasPermission(PERMISSION.CLIENTS_MANAGE)}
        />
      </Suspense>
    </div>
  )
}
