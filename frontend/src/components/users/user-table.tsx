import { type ColumnDef, flexRender, getCoreRowModel, useReactTable } from '@tanstack/react-table'
import { KeyRound, MonitorSmartphone, MoreHorizontal, Pencil, Phone, Trash2 } from 'lucide-react'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Button } from '@/components/ui/button'
import { formatDateTimeShort } from '@/lib/date-utils'
import { UserTableSkeleton } from './user-table-skeleton'
import { UserTableError } from './user-table-error'
import { UserTableEmpty } from './user-table-empty'
import { UserStatusBadge } from './user-status-badge'
import type { UserResponse, UserRoleDetail } from '@/lib/api-generated'
import { Badge } from '@/components/ui/badge'
import { m } from '@/paraglide/messages'

interface UserTableProps {
  data?: UserResponse[]
  isLoading?: boolean
  error?: Error
  onViewDetail?: (user: UserResponse) => void
  onEdit?: (user: UserResponse) => void
  onDelete?: (user: UserResponse) => void
  onResetPassword?: (user: UserResponse) => void
  onManageSessions?: (user: UserResponse) => void
  onManagePhone?: (user: UserResponse) => void
}

function createUserColumns(
  onViewDetail?: (user: UserResponse) => void,
  onEdit?: (user: UserResponse) => void,
  onDelete?: (user: UserResponse) => void,
  onResetPassword?: (user: UserResponse) => void,
  onManageSessions?: (user: UserResponse) => void,
  onManagePhone?: (user: UserResponse) => void
): ColumnDef<UserResponse>[] {
  return [
    {
      id: 'id',
      accessorKey: 'id',
      header: m['users.table_id'](),
      cell: ({ row }) => (
        <div className="font-mono text-xs" data-testid={`user-table-${row.index}-id`}>
          {String(row.getValue('id')).slice(0, 8)}...
        </div>
      ),
    },
    {
      accessorKey: 'email',
      header: m['users.table_email'](),
      cell: ({ row }) => {
        const email = String(row.getValue('email') ?? '') || '-'
        return (
          <div className="max-w-xs truncate" title={email}>
            {email}
          </div>
        )
      },
    },
    {
      id: 'phone',
      // Backend-derived masked value only (`138****8000`); `-` when unbound.
      header: () => <span data-testid="users-table-phone">{m['users.table_phone']()}</span>,
      cell: ({ row }) => (
        <div className="font-mono text-xs" data-testid={`user-table-${row.index}-phone`}>
          {row.original.phoneMasked ?? '-'}
        </div>
      ),
    },
    {
      accessorKey: 'nickname',
      header: m['users.table_nickname'](),
      cell: ({ row }) => row.getValue('nickname') || '-',
    },
    {
      id: 'roles',
      header: m['users.table_roles'](),
      cell: ({ row }) => {
        const user = row.original
        const roles = user?.roles || []

        if (roles.length === 0) {
          return <span className="text-sm text-muted-foreground">{m['users.no_roles']()}</span>
        }

        return (
          <div className="flex flex-wrap gap-1" data-testid={`user-table-${row.index}-roles`}>
            {roles.slice(0, 2).map((role: UserRoleDetail) => (
              <Badge key={role.id} variant="secondary" className="text-xs">
                {role.name}
              </Badge>
            ))}
            {roles.length > 2 && (
              <Badge variant="outline" className="text-xs">
                +{roles.length - 2}
              </Badge>
            )}
          </div>
        )
      },
    },
    {
      accessorKey: 'status',
      header: m['users.table_status'](),
      cell: ({ row }) => {
        const status = row.original.status
        return <UserStatusBadge status={status} testId={`user-table-status-${status}`} />
      },
    },
    {
      accessorKey: 'createdAt',
      header: m['users.table_created_at'](),
      cell: ({ row }) => {
        const date = row.getValue('createdAt') as string
        return date ? formatDateTimeShort(date) : '-'
      },
    },
    {
      id: 'actions',
      header: m['users.table_actions'](),
      cell: ({ row }) => {
        const hasMenuActions = Boolean(
          onEdit || onResetPassword || onManageSessions || onManagePhone || onDelete
        )
        return (
          <div className="flex items-center gap-2" data-testid={`user-table-${row.index}-actions`}>
            {onViewDetail && (
              <button
                onClick={() => onViewDetail(row.original)}
                className="text-sm text-primary hover:text-primary/80"
                data-testid={`user-table-${row.index}-detail-button`}
              >
                {m['users.table_detail']()}
              </button>
            )}
            {hasMenuActions && (
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="ghost"
                    className="h-8 w-8 p-0"
                    data-testid={`user-table-${row.index}-actions-menu`}
                  >
                    <span className="sr-only">{m['users.table_open_actions']()}</span>
                    <MoreHorizontal className="h-4 w-4" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                  {onEdit && (
                    <DropdownMenuItem
                      onClick={() => onEdit(row.original)}
                      data-testid={`user-table-${row.index}-edit-button`}
                    >
                      <Pencil className="mr-2 h-4 w-4" />
                      {m['common.edit']()}
                    </DropdownMenuItem>
                  )}
                  {onResetPassword && (
                    <DropdownMenuItem
                      onClick={() => onResetPassword(row.original)}
                      data-testid={`user-table-${row.index}-reset-password-button`}
                    >
                      <KeyRound className="mr-2 h-4 w-4" />
                      {m['users.reset_password_title']()}
                    </DropdownMenuItem>
                  )}
                  {onManageSessions && (
                    <DropdownMenuItem
                      onClick={() => onManageSessions(row.original)}
                      data-testid={`user-table-${row.index}-sessions-button`}
                    >
                      <MonitorSmartphone className="mr-2 h-4 w-4" />
                      {m['users.sessions.entry_button']()}
                    </DropdownMenuItem>
                  )}
                  {onManagePhone && (
                    <DropdownMenuItem
                      onClick={() => onManagePhone(row.original)}
                      data-testid={`user-table-${row.index}-manage-phone-button`}
                    >
                      <Phone className="mr-2 h-4 w-4" />
                      {m['users.phone_manage_entry']()}
                    </DropdownMenuItem>
                  )}
                  {onDelete && (onEdit || onResetPassword || onManageSessions || onManagePhone) && (
                    <DropdownMenuSeparator />
                  )}
                  {onDelete && (
                    <DropdownMenuItem
                      onClick={() => onDelete(row.original)}
                      className="text-destructive focus:text-destructive"
                      data-testid={`user-table-${row.index}-delete-button`}
                    >
                      <Trash2 className="mr-2 h-4 w-4" />
                      {m['common.delete']()}
                    </DropdownMenuItem>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
        )
      },
    },
  ]
}

export function UserTable({
  data,
  isLoading = false,
  error,
  onViewDetail,
  onEdit,
  onDelete,
  onResetPassword,
  onManageSessions,
  onManagePhone,
}: UserTableProps) {
  const columns = createUserColumns(
    onViewDetail,
    onEdit,
    onDelete,
    onResetPassword,
    onManageSessions,
    onManagePhone
  )

  const table = useReactTable({
    data: data ?? [],
    columns,
    getCoreRowModel: getCoreRowModel(),
  })

  if (isLoading) {
    return <UserTableSkeleton />
  }

  if (error) {
    return <UserTableError error={error} />
  }

  if (!data || data.length === 0) {
    return <UserTableEmpty onCreateUser={() => {}} />
  }

  return (
    <div className="rounded-md border">
      <Table data-testid="users-table">
        <TableHeader>
          {table.getHeaderGroups().map((headerGroup) => (
            <TableRow key={headerGroup.id}>
              {headerGroup.headers.map((header) => (
                <TableHead key={header.id}>
                  {header.isPlaceholder
                    ? null
                    : flexRender(header.column.columnDef.header, header.getContext())}
                </TableHead>
              ))}
            </TableRow>
          ))}
        </TableHeader>
        <TableBody>
          {table.getRowModel().rows?.length ? (
            table.getRowModel().rows.map((row) => (
              <TableRow
                key={row.id}
                data-state={row.getIsSelected() && 'selected'}
                data-testid={`user-row-${row.index}`}
              >
                {row.getVisibleCells().map((cell) => (
                  <TableCell key={cell.id}>
                    {flexRender(cell.column.columnDef.cell, cell.getContext())}
                  </TableCell>
                ))}
              </TableRow>
            ))
          ) : (
            <TableRow>
              <TableCell colSpan={columns.length} className="h-24 text-center">
                {m['common.no_results']()}
              </TableCell>
            </TableRow>
          )}
        </TableBody>
      </Table>
    </div>
  )
}
