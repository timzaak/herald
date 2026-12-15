import { Suspense, useMemo, useState, type ReactNode } from 'react'
import { useNavigate } from '@tanstack/react-router'
import { useQuery, useSuspenseQuery } from '@tanstack/react-query'
import { ArrowLeft, ChevronDown, Search } from 'lucide-react'
import { AccessDenied, SpinnerFallback } from '@/components/shared'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Input } from '@/components/ui/input'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import {
  adminUserEffectivePermissionsQueryOptions,
  adminUserQueryOptions,
  adminUserRolesQueryOptions,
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
import type { EffectivePermission, UserRoleDetail } from '@/lib/api-generated'

/**
 * Read-only user detail page: basic info, the user's roles (each expandable
 * to its description), effective permissions (collapsed by default), and
 * active sessions. Mutating actions stay on the list page's edit dialog and
 * row actions menu.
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
  const { data: effectivePermissionsResponse, isLoading: isLoadingEffectivePermissions } = useQuery(
    adminUserEffectivePermissionsQueryOptions(realmId, userId)
  )
  const roles = userRolesResponse?.data?.roles ?? []
  const effectivePermissions = useMemo(
    () => effectivePermissionsResponse?.permissions ?? [],
    [effectivePermissionsResponse?.permissions]
  )

  // The sessions endpoint requires users.manage — a view-only admin would
  // only get a 403, which must not render as a false "empty" state. Hide
  // what the caller cannot read (same gating as the old list-page sessions
  // entry).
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

      <EffectivePermissionsCard
        permissions={effectivePermissions}
        isLoading={isLoadingEffectivePermissions}
      />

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

function formatRoleSource(source: string): string {
  if (source === 'manual') return m['users.detail_role_source_manual']()
  if (source === 'payment') return m['users.detail_role_source_payment']()
  return source
}

/** One role row: expand to see the role's description. */
function RoleDetailItem({ role }: { role: UserRoleDetail }) {
  return (
    <Collapsible data-testid={`user-detail-role-${role.id}`}>
      <CollapsibleTrigger
        className="flex w-full items-center gap-2 rounded-md border px-3 py-2 text-left text-sm hover:bg-accent"
        data-testid={`user-detail-role-${role.id}-trigger`}
      >
        <Badge variant="secondary">{role.name}</Badge>
        <Badge variant="outline" className="text-xs font-normal">
          {formatRoleSource(role.source)}
        </Badge>
        <span className="flex-1" />
        <ChevronDown className="h-4 w-4 shrink-0 text-muted-foreground" />
      </CollapsibleTrigger>
      <CollapsibleContent
        className="rounded-b-md border-x border-b px-3 py-3"
        data-testid={`user-detail-role-${role.id}-content`}
      >
        <p className="text-xs font-medium text-muted-foreground">
          {m['users.detail_role_description']()}
        </p>
        <p className="text-sm">{role.description || '-'}</p>
      </CollapsibleContent>
    </Collapsible>
  )
}

/**
 * Aggregated effective permissions across all assigned roles and direct grants,
 * with descriptions and source attribution (which role(s) or direct grant
 * conferred each permission). Collapsed by default to keep the detail page compact.
 */
function EffectivePermissionsCard({
  permissions,
  isLoading,
}: {
  permissions: EffectivePermission[]
  isLoading: boolean
}) {
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const query = search.trim().toLowerCase()

  const filtered = useMemo(() => {
    if (!query) return permissions
    return permissions.filter((perm) => {
      if (perm.name.toLowerCase().includes(query)) return true
      if (perm.description?.toLowerCase().includes(query)) return true
      return perm.sources.some((src) => {
        if (src.source === 'direct') {
          return (
            'direct'.includes(query) ||
            m['users.detail_permission_source_direct']().toLowerCase().includes(query)
          )
        }
        return src.roleName?.toLowerCase().includes(query) ?? false
      })
    })
  }, [permissions, query])

  return (
    <Card data-testid="user-detail-effective-permissions">
      <Collapsible open={open} onOpenChange={setOpen}>
        <CardHeader className="p-0">
          <CollapsibleTrigger
            type="button"
            className="flex w-full items-center justify-between gap-2 rounded-lg p-6 text-left hover:bg-accent/50"
            data-testid="user-detail-effective-permissions-trigger"
          >
            <div className="flex items-center gap-2">
              <CardTitle>{m['users.detail_effective_permissions']()}</CardTitle>
              {!isLoading && (
                <Badge variant="secondary" data-testid="user-detail-effective-permissions-count">
                  {permissions.length}
                </Badge>
              )}
            </div>
            <ChevronDown
              className={`h-4 w-4 shrink-0 text-muted-foreground transition-transform ${open ? 'rotate-180' : ''}`}
            />
          </CollapsibleTrigger>
        </CardHeader>
        <CollapsibleContent>
          <CardContent className="space-y-3 pt-0">
            {isLoading ? (
              <p className="text-sm text-muted-foreground">{m['common.loading']()}</p>
            ) : permissions.length === 0 ? (
              <p className="text-sm text-muted-foreground">
                {m['users.detail_effective_permissions_empty']()}
              </p>
            ) : (
              <>
                <div className="relative w-full sm:w-72">
                  <Search className="pointer-events-none absolute left-2.5 top-2.5 h-4 w-4 text-muted-foreground" />
                  <Input
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    placeholder={m['users.detail_effective_permissions_search']()}
                    className="h-9 pl-8 text-sm"
                    data-testid="user-detail-effective-permissions-search"
                  />
                </div>
                {filtered.length === 0 ? (
                  <p className="text-sm text-muted-foreground">
                    {m['users.detail_effective_permissions_no_match']()}
                  </p>
                ) : (
                  <div
                    className="max-h-96 overflow-y-auto rounded-md border"
                    data-testid="user-detail-effective-permissions-scroll"
                  >
                    <Table data-testid="user-detail-effective-permissions-table">
                      <TableHeader>
                        <TableRow>
                          <TableHead>{m['users.detail_permission_column']()}</TableHead>
                          <TableHead>{m['users.detail_permission_description_column']()}</TableHead>
                          <TableHead>{m['users.detail_permission_granted_by_column']()}</TableHead>
                        </TableRow>
                      </TableHeader>
                      <TableBody>
                        {filtered.map((perm) => (
                          <TableRow
                            key={perm.name}
                            data-testid={`effective-permission-row-${perm.name.replace('.', '-')}`}
                          >
                            <TableCell className="whitespace-nowrap">
                              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs text-foreground">
                                {perm.name}
                              </code>
                            </TableCell>
                            <TableCell className="whitespace-normal text-sm text-muted-foreground">
                              {perm.description || '-'}
                            </TableCell>
                            <TableCell>
                              <div className="flex flex-wrap gap-1">
                                {perm.sources.map((src, idx) =>
                                  src.source === 'direct' ? (
                                    <Badge
                                      key={`direct-${idx}`}
                                      variant="outline"
                                      className="text-xs"
                                    >
                                      {m['users.detail_permission_source_direct']()}
                                    </Badge>
                                  ) : (
                                    <Badge
                                      key={src.roleId ?? `role-${idx}`}
                                      variant="secondary"
                                      className="text-xs"
                                    >
                                      {src.roleName ?? src.roleId}
                                    </Badge>
                                  )
                                )}
                              </div>
                            </TableCell>
                          </TableRow>
                        ))}
                      </TableBody>
                    </Table>
                  </div>
                )}
              </>
            )}
          </CardContent>
        </CollapsibleContent>
      </Collapsible>
    </Card>
  )
}
