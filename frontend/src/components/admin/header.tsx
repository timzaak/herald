import { UserDropdown } from './user-dropdown'
import { useRealmId } from '@/stores/auth-store'

export function Header({ children }: React.PropsWithChildren) {
  const realmId = useRealmId()

  return (
    <header className="border-b border-border bg-card px-6 py-3" data-testid="admin-header">
      <div className="flex items-center justify-between">
        {children}
        <div className="flex-1" />
        <div className="flex items-center gap-4">
          <UserDropdown realmId={realmId} />
        </div>
      </div>
    </header>
  )
}
