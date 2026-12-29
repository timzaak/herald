import { useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useStore } from '@tanstack/react-form'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { PasswordInput } from '@/components/ui/password-input'
import { Label } from '@/components/ui/label'
import { Badge } from '@/components/ui/badge'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { getFieldErrorMessage } from '@/lib/form-utils'
import { withTimeout } from '@/lib/totp-utils'
import { obtainReauthToken } from '@/lib/reauth-flow'
import { formatDateTimeShort } from '@/lib/date-utils'
import { passkeyListQueryOptions, queryKeys } from '@/data/query-options'
import { handleRenamePasskeyCredential, handleDeletePasskeyCredential } from '@/lib/api-generated'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { z } from 'zod'
import { m } from '@/paraglide/messages'
import type { PasskeyCredentialViewResponse } from '@/lib/api-generated'

const nicknameSchema = z.object({
  nickname: z.string().min(1).max(128),
})

const deletePasswordSchema = z.object({
  password: z.string().min(1, m['profile.totp_password_required']()),
})

interface PasskeyListProps {
  onAdd: () => void
}

interface RenameState {
  credentialId: string
  nickname: string
}

// Own component so each editing target gets a fresh form instance seeded with the current nickname.
function PasskeyRenameForm({ target, onClose }: { target: RenameState; onClose: () => void }) {
  const renameMutation = useFormMutation({
    mutationFn: async (vars: { credentialId: string; nickname: string }) => {
      const response = await withTimeout(
        handleRenamePasskeyCredential({
          path: { credentialId: vars.credentialId },
          body: { nickname: vars.nickname },
        })
      )
      if (response.error) {
        throw new Error(m['profile.passkey_list_rename_failed']())
      }
      return response.data
    },
    getSuccessMessage: () => m['profile.passkey_list_rename_success'](),
    invalidateQueries: [queryKeys.passkeyList()],
    onSuccess: () => {
      onClose()
    },
  })

  const form = useAppForm({
    schema: nicknameSchema,
    defaultValues: { nickname: target.nickname },
    onSubmit: async ({ value }) => {
      void renameMutation.mutate({
        credentialId: target.credentialId,
        nickname: value.nickname,
      })
    },
  })

  return (
    <AppForm>
      <form
        onSubmit={(e) => {
          e.preventDefault()
          e.stopPropagation()
          form.handleSubmit()
        }}
        className="space-y-4"
      >
        <form.Field name="nickname">
          {(field) => (
            <div className="space-y-2">
              <Label htmlFor="rename-nickname">
                {m['profile.passkey_register_nickname_label']()}
              </Label>
              <Input
                id="rename-nickname"
                type="text"
                value={field.state.value ?? ''}
                onChange={(e) => field.handleChange(e.target.value)}
                placeholder={m['profile.passkey_list_rename_placeholder']()}
                data-testid="passkey-rename-input"
                autoFocus
              />
              {(field.state.meta.isTouched || form.state.isSubmitted) &&
                field.state.meta.errors.length > 0 && (
                  <p className="text-sm text-destructive">
                    {getFieldErrorMessage(field.state.meta)}
                  </p>
                )}
            </div>
          )}
        </form.Field>

        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" variant="outline" onClick={onClose}>
            {m['profile.passkey_list_rename_cancel']()}
          </Button>
          <Button
            type="submit"
            loading={renameMutation.isSubmitting}
            data-testid="passkey-rename-submit-button"
          >
            {m['profile.passkey_list_rename_save']()}
          </Button>
        </div>
      </form>
    </AppForm>
  )
}

// Deleting the LAST credential (US-PK-009) shows a risk-confirmation dialog first.
export function PasskeyList({ onAdd }: PasskeyListProps) {
  const queryClient = useQueryClient()
  const { data, isLoading } = useQuery(passkeyListQueryOptions)
  const credentials: PasskeyCredentialViewResponse[] = data?.credentials ?? []

  const [renameTarget, setRenameTarget] = useState<RenameState | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<PasskeyCredentialViewResponse | null>(null)
  const isLastCredential = deleteTarget !== null && credentials.length <= 1

  const [isDeleting, setIsDeleting] = useState(false)
  const [deletePasswordError, setDeletePasswordError] = useState<string | null>(null)

  const deleteForm = useAppForm({
    schema: deletePasswordSchema,
    defaultValues: { password: '' },
    onSubmit: async ({ value }) => {
      await confirmDelete(value.password)
    },
  })

  // Reading deleteForm.state.values.password directly in render does not re-render (TanStack Form v1).
  const deletePasswordValue = useStore(deleteForm.store, (state) => state.values.password)

  const confirmDelete = async (password: string) => {
    if (!deleteTarget) return
    setIsDeleting(true)
    setDeletePasswordError(null)
    try {
      // Single-use reauth ticket from the user's password, then delete with it.
      const reauthToken = await obtainReauthToken('remove_authenticator', password)
      const response = await withTimeout(
        handleDeletePasskeyCredential({
          path: { credentialId: deleteTarget.credentialId },
          body: { reauthToken },
        })
      )
      if (response.error) {
        throw response.error
      }
      await queryClient.invalidateQueries({ queryKey: queryKeys.passkeyList() })
      toast.success(m['profile.passkey_list_delete_success']())
      setDeleteTarget(null)
    } catch (error) {
      // Reauth failures (wrong password / expired) inline; other errors map to the generic failed toast.
      const status = (error as { status?: number }).status
      if (status === 401 || status === 409) {
        setDeletePasswordError(
          status === 401 ? m['reauth.wrong_password']() : m['reauth.expired']()
        )
      } else {
        toast.error(m['profile.passkey_list_delete_failed']())
      }
    } finally {
      setIsDeleting(false)
    }
  }

  if (isLoading) {
    return (
      <div className="space-y-2" data-testid="passkey-list">
        <p className="text-muted-foreground">{m['profile.passkey_loading']()}</p>
      </div>
    )
  }

  if (credentials.length === 0) {
    return (
      <div className="space-y-4" data-testid="passkey-empty-state">
        <p className="text-muted-foreground">{m['profile.passkey_list_empty']()}</p>
        <Button onClick={onAdd} data-testid="passkey-add-button">
          {m['profile.passkey_add_button']()}
        </Button>
      </div>
    )
  }

  return (
    <div className="space-y-4" data-testid="passkey-list">
      <div className="flex justify-end">
        <Button onClick={onAdd} data-testid="passkey-add-button">
          {m['profile.passkey_add_button']()}
        </Button>
      </div>

      <div className="divide-y divide-border">
        {credentials.map((cred) => (
          <div
            key={cred.credentialId}
            className="space-y-3 py-4 first:pt-0"
            data-testid={`passkey-item-${cred.credentialId}`}
          >
            <div className="flex items-start justify-between gap-2">
              <div className="space-y-1">
                <p className="font-medium">
                  {cred.nickname ?? m['profile.passkey_register_nickname_placeholder']()}
                </p>
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground">
                  <span>
                    {m['profile.passkey_list_created']()} {formatDateTimeShort(cred.createdAt)}
                  </span>
                  <span>
                    {m['profile.passkey_list_last_used']()}{' '}
                    {cred.lastUsedAt
                      ? formatDateTimeShort(cred.lastUsedAt)
                      : m['profile.passkey_list_never_used']()}
                  </span>
                </div>
              </div>
              <Badge variant={cred.backupState ? 'default' : 'secondary'}>
                {cred.backupEligible && cred.backupState
                  ? m['profile.passkey_list_synced']()
                  : m['profile.passkey_list_device_only']()}
              </Badge>
            </div>

            <div className="flex flex-wrap gap-2">
              <Button
                variant="outline"
                size="sm"
                onClick={() =>
                  setRenameTarget({
                    credentialId: cred.credentialId,
                    nickname: cred.nickname ?? '',
                  })
                }
              >
                {m['profile.passkey_list_rename']()}
              </Button>
              <Button
                variant="destructive"
                size="sm"
                className="h-11 md:h-7"
                onClick={() => setDeleteTarget(cred)}
                data-testid="passkey-delete-button"
              >
                {m['profile.passkey_list_delete']()}
              </Button>
            </div>
          </div>
        ))}
      </div>

      {/* Rename dialog */}
      <Dialog open={renameTarget !== null} onOpenChange={(open) => !open && setRenameTarget(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{m['profile.passkey_list_rename_title']()}</DialogTitle>
          </DialogHeader>
          {renameTarget && (
            <PasskeyRenameForm
              key={renameTarget.credentialId}
              target={renameTarget}
              onClose={() => setRenameTarget(null)}
            />
          )}
        </DialogContent>
      </Dialog>

      {/* Delete confirmation (always shown; carries the extra risk copy when last) */}
      <Dialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) {
            setDeleteTarget(null)
            setDeletePasswordError(null)
            deleteForm.reset()
          }
        }}
      >
        <DialogContent data-testid="passkey-delete-confirm-dialog">
          <DialogHeader>
            <DialogTitle>{m['profile.passkey_delete_confirm_title']()}</DialogTitle>
            <DialogDescription>
              {m['profile.passkey_delete_confirm_description']()}
            </DialogDescription>
          </DialogHeader>
          {isLastCredential && (
            <p className="text-sm font-medium text-destructive">
              {m['profile.passkey_delete_last_warning']()}
            </p>
          )}
          <AppForm>
            <form
              onSubmit={(e) => {
                e.preventDefault()
                e.stopPropagation()
                deleteForm.handleSubmit()
              }}
              className="space-y-2"
            >
              <deleteForm.Field name="password">
                {(field) => (
                  <div className="space-y-2">
                    <Label htmlFor="passkey-delete-password">{m['reauth.password_label']()}</Label>
                    <PasswordInput
                      id="passkey-delete-password"
                      value={field.state.value ?? ''}
                      onChange={(e) => {
                        field.handleChange(e.target.value)
                      }}
                      data-testid="passkey-delete-password-input"
                      autoFocus
                      autoComplete="current-password"
                    />
                    {(field.state.meta.isTouched || deleteForm.state.isSubmitted) &&
                      field.state.meta.errors.length > 0 && (
                        <p className="text-sm text-destructive">
                          {getFieldErrorMessage(field.state.meta)}
                        </p>
                      )}
                  </div>
                )}
              </deleteForm.Field>
              {deletePasswordError && (
                <p className="text-sm text-destructive" data-testid="passkey-delete-password-error">
                  {deletePasswordError}
                </p>
              )}
              <DialogFooter>
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    setDeleteTarget(null)
                    setDeletePasswordError(null)
                    deleteForm.reset()
                  }}
                  disabled={isDeleting}
                >
                  {m['profile.passkey_delete_cancel_button']()}
                </Button>
                <Button
                  type="submit"
                  variant="destructive"
                  disabled={isDeleting || !deletePasswordValue}
                  data-testid="passkey-delete-confirm-button"
                >
                  {isDeleting
                    ? m['reauth.submitting']()
                    : m['profile.passkey_delete_confirm_button']()}
                </Button>
              </DialogFooter>
            </form>
          </AppForm>
        </DialogContent>
      </Dialog>
    </div>
  )
}
