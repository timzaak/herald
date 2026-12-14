import { Suspense, type ReactNode } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { useQuery, useSuspenseQuery } from '@tanstack/react-query'
import { ArrowLeft, ChevronDown } from 'lucide-react'
import { AccessDenied, PermissionTag, SpinnerFallback } from '@/components/shared'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import {
  adminUserQueryOptions,
  adminUserRolesQueryOptions,
  rolePermissionsQueryOptions,
  userSessionsQueryOptions,
} from '@/data/query-options'
import { usePermission } from '@/hooks/use-permission'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { UserStatusBadge } from './user-status-badge'
import { formatDateTimeShort } from '@/lib/date-utils'
import {
  realmPath,
  useLastPathSegment,
  useResolvedRealmContext,
  useResolvedRealmId,
} from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'
import type { UserRoleDetail } from '@/lib/api-generated'

/**
 * Read-only user detail page: basic info, the user's roles (each expandable
 * to its description + permissions), and active sessions. Mutating actions
 * stay on the list page's edit dialog and row actions menu.
 */
export function UserDetailPage() {
  const realmId = useResolvedRealmId()
  const userId = useLastPathSegment(0)
  const { hasPermission } = usePermission()

  // Gate before the suspense query: without users.view the fetch itself is a
  // 403 — answer with the notice rather than an error boundary.
  if (!hasPermission(PERMISSION.USERS_VIEW)) {
    return <AccessDenied />
  }

  return (
    <div className="container mx-auto max-w-4xl px-6 py-6" data-testid="user-detail-page">
      <Suspense fallback={<SpinnerFallback dataTestId="user-detail-loading" />}>
        <UserDetailContent realmId={realmId} userId={userId} />
      </Suspense>
    </div>
  )
}

function UserDetailContent({ realmId, userId }: { realmId: string; userId: string }) {
  const navigate = useNavigate()
  const realmContext = useResolvedRealmContext()
  const { hasPermission } = usePermission()
  const { data: user } = useSuspenseQuery(adminUserQueryOptions(realmId, userId))
  const { data: userRolesResponse, isLoading: isLoadingRoles } = useQuery(
    adminUserRolesQueryOptions(realmId, userId)
  )
  const roles = userRolesResponse?.data?.roles ?? []

  // The sessions endpoint requires users.manage — a view-only admin would
  // only get a 403, which must not render as a false "empty" state. Hide
  // what the caller cannot read (same gating as the old list-page sessions
  // entry). RolePermissions checks roles.view itself.
  const canViewSessions = hasPermission(PERMISSION.USERS_MANAGE)

  return (
    <div className="space-y-6">
      <div className="flex items-center gap-4">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => navigate({ to: realmPath(realmContext, '/manage/users') })}
          data-testid="user-detail-back-button"
        >
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div>
          <h1 className="text-2xl font-bold" data-testid="user-detail-title">
            {user.nickname || user.email}
          </h1>
          <p className="text-sm text-muted-foreground" data-testid="user-detail-subtitle">
            {user.email}
          </p>
        </div>
      </div>

      <Card data-testid="user-detail-basic-info">
        <CardHeader>
          <CardTitle>{m['users.detail_basic_info']()}</CardTitle>
        </CardHeader>
        <CardContent>
          <dl className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2">
            <DetailField
              label={m['users.table_id']()}
              value={<span className="font-mono text-xs">{user.id}</span>}
              testId="user-detail-id"
            />
            <DetailField
              label={m['users.table_email']()}
              value={user.email}
              testId="user-detail-email"
            />
            <DetailField
              label={m['users.table_phone']()}
              value={user.phoneMasked ?? '-'}
              testId="user-detail-phone"
            />
            <DetailField
              label={m['users.table_nickname']()}
              value={user.nickname || '-'}
              testId="user-detail-nickname"
            />
            <DetailField
              label={m['users.table_status']()}
              value={<UserStatusBadge status={user.status} />}
              testId="user-detail-status"
            />
            <DetailField
              label={m['users.table_created_at']()}
              value={user.createdAt ? formatDateTimeShort(user.createdAt) : '-'}
              testId="user-detail-created-at"
            />
          </dl>
        </CardContent>
      </Card>

      <Card data-testid="user-detail-roles">
        <CardHeader>
          <CardTitle>{m['users.table_roles']()}</CardTitle>
        </CardHeader>
        <CardContent className="space-y-2">
          {isLoadingRoles ? (
            <p className="text-sm text-muted-foreground">{m['common.loading']()}</p>
          ) : roles.length === 0 ? (
            <p className="text-sm text-muted-foreground">{m['users.no_roles']()}</p>
          ) : (
            roles.map((role) => <RoleDetailItem key={role.id} role={role} />)
          )}
        </CardContent>
      </Card>

      {canViewSessions && <SessionsCard realmId={realmId} userId={userId} />}
    </div>
  )
}

/** Mounted only for users.manage holders: the sessions endpoint 403s for view-only admins. */
function SessionsCard({ realmId, userId }: { realmId: string; userId: string }) {
  const { data: sessions, isLoading: isLoadingSessions } = useQuery(
    userSessionsQueryOptions(realmId, userId)
  )

  return (
    <Card data-testid="user-detail-sessions">
      <CardHeader>
        <CardTitle>{m['users.detail_sessions']()}</CardTitle>
      </CardHeader>
      <CardContent>
        {isLoadingSessions ? (
          <p className="text-sm text-muted-foreground">{m['common.loading']()}</p>
        ) : !sessions || sessions.length === 0 ? (
          <p className="text-sm text-muted-foreground">{m['users.detail_no_sessions']()}</p>
        ) : (
          <div className="rounded-md border">
            <Table data-testid="user-detail-sessions-table">
              <TableHeader>
                <TableRow>
                  <TableHead>{m['users.sessions.table_client_app']()}</TableHead>
                  <TableHead>{m['users.sessions.table_user_agent']()}</TableHead>
                  <TableHead>{m['users.sessions.table_client_ip']()}</TableHead>
                  <TableHead>{m['users.sessions.table_created_at']()}</TableHead>
                  <TableHead>{m['users.detail_expires_at']()}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {sessions.map((session) => (
                  <TableRow key={session.familyId}>
                    <TableCell>{session.clientAppName ?? session.clientAppId}</TableCell>
                    <TableCell className="max-w-xs truncate" title={session.userAgent ?? ''}>
                      {session.userAgent ?? '-'}
                    </TableCell>
                    <TableCell>{session.clientIp ?? '-'}</TableCell>
                    <TableCell>
                      {session.createdAt ? formatDateTimeShort(session.createdAt) : '-'}
                    </TableCell>
                    <TableCell>
                      {session.absoluteExpiresAt
                        ? formatDateTimeShort(session.absoluteExpiresAt)
                        : '-'}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </CardContent>
    </Card>
  )
}

function DetailField({
  label,
  value,
  testId,
}: {
  label: string
  value: ReactNode
  testId: string
}) {
  return (
    <div className="space-y-1" data-testid={testId}>
      <dt className="text-xs font-medium text-muted-foreground">{label}</dt>
      <dd className="text-sm">{value}</dd>
    </div>
  )
}

/** One role row: expand to see the role's description and its permissions. */
function RoleDetailItem({ role }: { role: UserRoleDetail }) {
  return (
    <Collapsible data-testid={`user-detail-role-${role.id}`}>
      <CollapsibleTrigger
        className="flex w-full items-center gap-2 rounded-md border px-3 py-2 text-left text-sm hover:bg-accent"
        data-testid={`user-detail-role-${role.id}-trigger`}
      >
        <Badge variant="secondary">{role.name}</Badge>
        <span className="flex-1" />
        <ChevronDown className="h-4 w-4 shrink-0 text-muted-foreground" />
      </CollapsibleTrigger>
      <CollapsibleContent
        className="space-y-3 rounded-b-md border-x border-b px-3 py-3"
        data-testid={`user-detail-role-${role.id}-content`}
      >
        <div>
          <p className="text-xs font-medium text-muted-foreground">
            {m['users.detail_role_description']()}
          </p>
          <p className="text-sm">{role.description || '-'}</p>
        </div>
        <RolePermissions roleId={role.id} />
      </CollapsibleContent>
    </Collapsible>
  )
}

/**
 * Mounted only inside an expanded role, so the permissions query runs lazily
 * on first expand and is cached by realmId+roleId afterwards. The endpoint
 * requires roles.view — hide the section rather than render a false
 * "no permissions" state for admins who cannot read it.
 */
function RolePermissions({ roleId }: { roleId: string }) {
  const realmId = useResolvedRealmId()
  const { hasPermission } = usePermission()
  const { data: permissions, isLoading } = useQuery(rolePermissionsQueryOptions(realmId, roleId))

  if (!hasPermission(PERMISSION.ROLES_VIEW)) {
    return null
  }

  return (
    <div data-testid={`user-detail-role-${roleId}-permissions`}>
      <p className="text-xs font-medium text-muted-foreground">
        {m['users.detail_role_permissions']()}
      </p>
      {isLoading ? (
        <p className="text-sm text-muted-foreground">{m['common.loading']()}</p>
      ) : !permissions || permissions.length === 0 ? (
        <p className="text-sm text-muted-foreground">{m['users.detail_role_no_permissions']()}</p>
      ) : (
        <div className="flex flex-wrap gap-1.5 pt-1">
          {permissions.map((permission) => (
            <PermissionTag key={permission.id} permission={permission.name} />
          ))}
        </div>
      )}
    </div>
  )
}
