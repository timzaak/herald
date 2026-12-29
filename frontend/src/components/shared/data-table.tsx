import {
  type ColumnDef,
  type RowData,
  flexRender,
  getCoreRowModel,
  useReactTable,
} from '@tanstack/react-table'
import type { ReactNode } from 'react'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { m } from '@/paraglide/messages'
import { getErrorMessage } from '@/lib/error-utils'
import { RetryAlert } from './retry-alert'
import { handleButtonKeyActivation } from './key-activation'

// Mobile column pruning: flagged columns render only from md upward (hidden, not shrunk).
// Declared once for the whole app; consumers rely on it without importing.
declare module '@tanstack/react-table' {
  // eslint-disable-next-line @typescript-eslint/no-unused-vars -- augmentation boilerplate: params must match the original interface
  interface ColumnMeta<TData extends RowData, TValue> {
    hiddenOnMobile?: boolean
  }
}

export interface DataTableProps<TData, TValue> {
  columns: ColumnDef<TData, TValue>[]
  data: TData[]
  isLoading?: boolean
  error?: unknown
  loadingMessage?: string
  errorMessage?: string
  emptyMessage?: string
  /** Refetches the backing query from the error state instead of a dead-end message. */
  onRetry?: () => void
  /** Rendered under the empty message (e.g. a create button) instead of a bare "no data". */
  emptyAction?: ReactNode
  onRowClick?: (row: TData) => void
  'data-testid'?: string
}

const coreRowModel = getCoreRowModel()

export function DataTable<TData, TValue>({
  columns,
  data,
  isLoading = false,
  error,
  loadingMessage,
  errorMessage,
  emptyMessage,
  onRetry,
  emptyAction,
  onRowClick,
  'data-testid': dataTestId,
}: DataTableProps<TData, TValue>) {
  const table = useReactTable({
    data,
    columns,
    getCoreRowModel: coreRowModel,
  })

  const testIdProps = dataTestId ? { 'data-testid': dataTestId } : undefined

  const resolvedLoadingMessage = loadingMessage ?? m['common.loading']()
  const resolvedEmptyMessage = emptyMessage ?? m['common.no_results']()

  if (isLoading) {
    return (
      <div className="py-8 text-center" {...testIdProps}>
        {resolvedLoadingMessage}
      </div>
    )
  }

  if (error) {
    if (onRetry) {
      return (
        <div {...testIdProps}>
          <RetryAlert
            message={errorMessage ?? m['error.error_prefix']({ message: getErrorMessage(error) })}
            onRetry={onRetry}
          />
        </div>
      )
    }
    return (
      <div className="py-8 text-center text-destructive" {...testIdProps}>
        {errorMessage ?? m['error.error_prefix']({ message: getErrorMessage(error) })}
      </div>
    )
  }

  if (data.length === 0) {
    return (
      <div className="space-y-3 py-8 text-center text-muted-foreground" {...testIdProps}>
        <p>{resolvedEmptyMessage}</p>
        {emptyAction}
      </div>
    )
  }

  return (
    <div className="rounded-md border" {...testIdProps}>
      <Table>
        <TableHeader>
          {table.getHeaderGroups().map((headerGroup) => (
            <TableRow key={headerGroup.id}>
              {headerGroup.headers.map((header) => (
                <TableHead
                  key={header.id}
                  className={
                    header.column.columnDef.meta?.hiddenOnMobile
                      ? 'hidden md:table-cell'
                      : undefined
                  }
                >
                  {header.isPlaceholder
                    ? null
                    : flexRender(header.column.columnDef.header, header.getContext())}
                </TableHead>
              ))}
            </TableRow>
          ))}
        </TableHeader>
        <TableBody>
          {table.getRowModel().rows.map((row) => (
            <TableRow
              key={row.id}
              data-state={row.getIsSelected() && 'selected'}
              className={onRowClick ? 'cursor-pointer' : undefined}
              onClick={() => onRowClick?.(row.original)}
              tabIndex={onRowClick ? 0 : undefined}
              onKeyDown={
                onRowClick
                  ? handleButtonKeyActivation(() => onRowClick?.(row.original), {
                      ignoreNestedInteractive: true,
                    })
                  : undefined
              }
            >
              {row.getVisibleCells().map((cell) => (
                <TableCell
                  key={cell.id}
                  className={
                    cell.column.columnDef.meta?.hiddenOnMobile ? 'hidden md:table-cell' : undefined
                  }
                >
                  {flexRender(cell.column.columnDef.cell, cell.getContext())}
                </TableCell>
              ))}
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </div>
  )
}
