import { useState } from 'react'
import { useLocation, useNavigate } from '@tanstack/react-router'
import { useQuery } from '@tanstack/react-query'
import { Key, Shield } from 'lucide-react'
import { useRealmId } from '@/stores/auth-store'
import { adminPermissionsQueryOptions, adminRolesQueryOptions } from '@/data/query-options'
import { useClientNames } from '@/data/use-client-names'
import { RolesWorkspace } from './roles-workspace'
import { CreateRoleDialog } from './create-role-dialog'
import { PermissionTable } from '@/components/permissions/permission-table'
import { CreatePermissionDialog } from '@/components/permissions/create-permission-dialog'
import { Card, CardContent } from '@/components/ui/card'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { PageHeader } from '@/components/shared'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { realmPath, resolvedRealmFromPath } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

export type AccessControlTab = 'roles' | 'permissions'

interface AccessControlPageProps {
  activeTab: AccessControlTab
}

export function AccessControlPage({ activeTab }: AccessControlPageProps) {
  const storeRealmId = useRealmId()
  const location = useLocation()
  const navigate = useNavigate()
  const realmContext = resolvedRealmFromPath(location.pathname)
  // useRealmId() 已兜底 'admin'；这里补路径解析失败时的 store 值
  const realmId = realmContext.realmId || storeRealmId

  const [createRoleOpen, setCreateRoleOpen] = useState(false)
  const [createPermissionOpen, setCreatePermissionOpen] = useState(false)

  const { hasPermission } = usePermission()
  const canViewRoles = hasPermission(PERMISSION.ROLES_VIEW)
  const canViewPermissions = hasPermission(PERMISSION.PERMISSIONS_VIEW)
  const canManageRoles = hasPermission(PERMISSION.ROLES_MANAGE)
  const canManagePermissions = hasPermission(PERMISSION.PERMISSIONS_MANAGE)
  const canManagePolicies = hasPermission(PERMISSION.POLICIES_MANAGE)

  const effectiveTab: AccessControlTab =
    activeTab === 'roles' && !canViewRoles && canViewPermissions
      ? 'permissions'
      : activeTab === 'permissions' && !canViewPermissions && canViewRoles
        ? 'roles'
        : activeTab

  const rolesQuery = useQuery({
    ...adminRolesQueryOptions(realmId),
    enabled: canViewRoles,
  })

  const permissionsQuery = useQuery({
    ...adminPermissionsQueryOptions(realmId),
    enabled: canViewPermissions,
  })

  // Client display names for role attribution; degrades to raw clientId if clients.view is absent.
  const clientNames = useClientNames(realmId)

  const handleTabChange = (nextTab: string) => {
    const targetPath = nextTab === 'permissions' ? '/manage/permissions' : '/manage/roles'
    void navigate({
      to: realmPath({ ...realmContext, realmId }, targetPath),
    })
  }

  const headerAction =
    effectiveTab === 'roles'
      ? {
          label: m['roles.add_button'](),
          onClick: () => setCreateRoleOpen(true),
          testId: 'role-create-button',
          show: canManageRoles,
        }
      : {
          label: m['permissions.add_button'](),
          onClick: () => setCreatePermissionOpen(true),
          testId: 'permission-create-button',
          show: canManagePermissions,
        }

  return (
    <div
      className="space-y-6"
      data-testid={effectiveTab === 'roles' ? 'roles-page' : 'permissions-page'}
    >
      <PageHeader
        title={m['roles.access_control_title']()}
        subtitle={m['roles.access_control_subtitle']()}
        headingTestId={effectiveTab === 'roles' ? 'roles-heading' : 'permissions-heading'}
        action={headerAction}
      />

      <Tabs value={effectiveTab} onValueChange={handleTabChange} className="space-y-4">
        <TabsList data-testid="access-control-tabs">
          {canViewRoles && (
            <TabsTrigger value="roles" className="gap-1.5" data-testid="access-control-tab-roles">
              <Shield className="h-3.5 w-3.5" />
              <span>{m['roles.tab_roles']()}</span>
              {rolesQuery.data && (
                <span className="ml-0.5 text-xs tabular-nums text-muted-foreground">
                  {rolesQuery.data.length}
                </span>
              )}
            </TabsTrigger>
          )}
          {canViewPermissions && (
            <TabsTrigger
              value="permissions"
              className="gap-1.5"
              data-testid="access-control-tab-permissions"
            >
              <Key className="h-3.5 w-3.5" />
              <span>{m['roles.tab_permissions']()}</span>
              {permissionsQuery.data && (
                <span className="ml-0.5 text-xs tabular-nums text-muted-foreground">
                  {permissionsQuery.data.length}
                </span>
              )}
            </TabsTrigger>
          )}
        </TabsList>

        {canViewRoles && (
          <TabsContent value="roles" className="mt-0">
            <RolesWorkspace
              roles={rolesQuery.data ?? []}
              isLoading={rolesQuery.isLoading}
              error={rolesQuery.error}
              onRetry={rolesQuery.refetch}
              onCreateRole={() => setCreateRoleOpen(true)}
              clientNames={clientNames}
              canManage={canManageRoles}
              canManagePermissions={canManagePolicies}
              canCreatePermissions={canManagePermissions}
            />
          </TabsContent>
        )}

        {canViewPermissions && (
          <TabsContent value="permissions" className="mt-0">
            <Card>
              <CardContent className="pt-6">
                <PermissionTable
                  permissions={permissionsQuery.data ?? []}
                  isLoading={permissionsQuery.isLoading}
                  error={permissionsQuery.error}
                  onRetry={permissionsQuery.refetch}
                  onCreatePermission={() => setCreatePermissionOpen(true)}
                  canManage={canManagePermissions}
                />
              </CardContent>
            </Card>
          </TabsContent>
        )}
      </Tabs>

      <CreateRoleDialog open={createRoleOpen} onOpenChange={setCreateRoleOpen} realmId={realmId} />

      <CreatePermissionDialog
        open={createPermissionOpen}
        onOpenChange={setCreatePermissionOpen}
        realmId={realmId}
        allPermissions={permissionsQuery.data ?? []}
      />
    </div>
  )
}
