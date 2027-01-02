import { useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { m } from '@/paraglide/messages'
import { eicError } from '@/lib/eic-error-utils'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { handleApiResponse } from '@/lib/api-utils'
import { queryKeys } from '@/data/query-options'
import { PERMISSION } from '@/lib/constants/auth-constants'
import { usePermission } from '@/hooks/use-permission'
import { ConfirmDialog } from '@/components/shared'

// EIC surfaces act on users and apps together, so every cross-domain view or
// write needs both scopes; keep this rule in one place.
export function useEicPermissions() {
  const { hasPermission: can } = usePermission()
  return {
    view: can(PERMISSION.USERS_VIEW) && can(PERMISSION.CLIENTS_VIEW),
    manage: can(PERMISSION.USERS_MANAGE) && can(PERMISSION.CLIENTS_MANAGE),
  }
}

export function useEicQuery<T>(
  key: readonly unknown[],
  request: () => Promise<{ data?: T; error?: unknown }>,
  enabled = true
) {
  const realm = useResolvedRealmId()
  return useQuery({
    queryKey: [...queryKeys.eic(realm), ...key],
    queryFn: async () => handleApiResponse(await request()),
    enabled,
    retry: false,
    refetchOnWindowFocus: false,
  })
}

type Action = {
  title: string
  details: ReactNode
  run: () => Promise<{ error?: unknown }>
  done?: () => void
  failed?: (error: unknown) => void
  savedMessage?: (result: unknown) => string
}

export function useEicAction() {
  const realm = useResolvedRealmId()
  const client = useQueryClient()
  const [action, ask] = useState<Action | null>(null)
  const mutation = useMutation({
    mutationFn: async (a: Action) => {
      const result = await a.run()
      if (result.error) throw result.error
      return result
    },
    onSuccess: (result, a) => {
      a.done?.()
      toast.success(a.savedMessage ? a.savedMessage(result) : m['eic.saved']())
    },
    onError: (error, a) => {
      a.failed?.(error)
      toast.error(eicError(error))
    },
    onSettled: () => {
      ask(null)
      return client.invalidateQueries({ queryKey: queryKeys.eic(realm) })
    },
    gcTime: 0,
  })
  const dialog = (
    <>
      {mutation.isPending && <p role="status">{m['eic.working']()}</p>}
      {mutation.isError && (
        <p role="alert">
          {eicError(mutation.error)} {m['eic.check']()}
        </p>
      )}
      {action && (
        <ConfirmDialog
          open
          title={action.title}
          description={action.details}
          contentClassName="max-h-[85vh] overflow-y-auto break-words [&_button]:min-h-11"
          confirmLabel={m['eic.confirm']()}
          cancelLabel={m['common.cancel']()}
          isPending={mutation.isPending}
          preventCloseOnConfirm
          onOpenChange={(open) => {
            if (!open && !mutation.isPending) ask(null)
          }}
          onConfirm={() => mutation.mutate(action)}
        />
      )}
    </>
  )
  return { ask, dialog, pending: mutation.isPending }
}
