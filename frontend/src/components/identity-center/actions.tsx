import type { UseQueryResult } from '@tanstack/react-query'
import { m } from '@/paraglide/messages'
import { eicError } from '@/lib/eic-error-utils'
import { Button } from '@/components/ui/button'
export function QueryFeedback({ query }: { query: UseQueryResult<unknown> }) {
  if (query.isError)
    return (
      <div role="alert">
        {eicError(query.error)}{' '}
        <Button
          type="button"
          className="min-h-11"
          variant="outline"
          onClick={() => query.refetch()}
        >
          {m['common.retry']()}
        </Button>
      </div>
    )
  return query.isFetching ? <p role="status">{m['eic.loading']()}</p> : null
}

export function Pages({
  page,
  total,
  size,
  change,
}: {
  page: number
  total: number
  size: number
  change: (p: number) => void
}) {
  if (page === 1 && total <= size) return null
  return (
    <div className="flex gap-2 items-center">
      <Button
        type="button"
        variant="outline"
        className="min-h-11"
        disabled={page <= 1}
        onClick={() => change(page - 1)}
      >
        {m['eic.prev']()}
      </Button>
      {page}
      <Button
        type="button"
        variant="outline"
        className="min-h-11"
        disabled={page * size >= total}
        onClick={() => change(page + 1)}
      >
        {m['eic.next']()}
      </Button>
    </div>
  )
}
