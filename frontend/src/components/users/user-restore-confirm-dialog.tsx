import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  getUserRestorePreview,
  confirmUserRestore,
  type UserRestorePreviewResponse,
} from '@/lib/api-generated'
import { handleApiResponse } from '@/lib/api-utils'
import { resolveApiError } from '@/lib/error-utils'
import { eicError } from '@/lib/eic-error-utils'
import { queryKeys } from '@/data/query-options'
import { ConfirmDialog } from '@/components/shared'
import { m } from '@/paraglide/messages'

export function UserRestoreConfirmDialog({
  preview,
  nickname,
  realmId,
  close,
  saved,
}: {
  preview: UserRestorePreviewResponse
  nickname?: string | null
  realmId: string
  close: () => void
  saved: () => void
}) {
  const client = useQueryClient()
  const [version, setVersion] = useState(preview)
  const path = { userId: preview.userId }
  const reload = useMutation({
    mutationFn: async () => handleApiResponse(await getUserRestorePreview({ path })),
    onSuccess: setVersion,
  })
  const restore = useMutation({
    mutationFn: async () =>
      handleApiResponse(
        await confirmUserRestore({
          path,
          body: { confirmed: true, nickname, previewVersion: version.previewVersion },
        })
      ),
    onSuccess: (r) => {
      toast.success(
        m['eic.immediate']() +
          ' ' +
          r.immediateReadyAppCount +
          ' · ' +
          m['eic.restoring']() +
          ' ' +
          r.scimReactivatingAppCount
      )
      saved()
    },
    onError: (error) => {
      const code = resolveApiError(error).code
      if (code === 'EIC_RESTORE_CONFIRMATION_REQUIRED') {
        reload.mutate()
        return
      }
      toast.error(eicError(error))
      client.invalidateQueries({ queryKey: queryKeys.eic(realmId) })
      if (code === 'EIC_USER_NOT_DISABLED') saved()
    },
  })
  return (
    <ConfirmDialog
      open
      title={m['eic.restore']()}
      description={
        <>
          {preview.email} · {m['eic.retained']()}
          {reload.isSuccess && <span role="alert">{m['eic.changed']()}</span>}
          {reload.isError ? (
            <span role="alert">{m['eic.loadError']()}</span>
          ) : version.retainedApps.length === 0 ? (
            <span>{m['eic.baseOnly']()}</span>
          ) : (
            version.retainedApps.map((a) => (
              <span key={a.clientAppId} className="block py-2">
                {a.clientName} · {a.protocol} ·{' '}
                {a.sources.map((s) => s.groupName ?? m['eic.direct']()).join(', ')} ·{' '}
                {a.restoreAction === 'immediate_access'
                  ? m['eic.immediate']()
                  : a.restoreAction === 'app_disabled'
                    ? m['eic.appDisabled']()
                    : a.restoreAction === 'scim_reactivate_required'
                      ? m['eic.reactivate']()
                      : m['eic.pending']()}
              </span>
            ))
          )}
        </>
      }
      confirmLabel={m['eic.restore']()}
      cancelLabel={m['common.cancel']()}
      contentClassName="max-h-[85vh] overflow-y-auto break-words [&_button]:min-h-11"
      preventCloseOnConfirm
      isPending={restore.isPending || reload.isPending}
      confirmDisabled={reload.isError}
      onConfirm={() => restore.mutate()}
      onOpenChange={(open) => {
        if (!open && !restore.isPending) close()
      }}
    />
  )
}
