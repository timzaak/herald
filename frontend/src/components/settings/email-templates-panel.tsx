import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { AlertCircle } from 'lucide-react'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardAction, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { m } from '@/paraglide/messages'
import { getErrorMessage } from '@/lib/error-utils'
import { resolveSaveErrorToast, throwWithStatus } from '@/lib/settings-mutation-errors'
import { formatDateTimeShort } from '@/lib/date-utils'
import {
  deleteEmailTemplate,
  type EmailTemplateContent,
  type EmailTemplateSlotResponse,
} from '@/lib/api-generated'
import { emailTemplatesQueryOptions, queryKeys } from '@/data/query-options'
import { cn } from '@/lib/utils'
import { EmailTemplateEditorDialog } from './email-template-editor-dialog'

const KIND_LABELS: Record<string, () => string> = {
  verify_email: () => m['settings.email_templates.type_verify_email'](),
  reset_password: () => m['settings.email_templates.type_reset_password'](),
  change_email: () => m['settings.email_templates.type_change_email'](),
  email_changed: () => m['settings.email_templates.type_email_changed'](),
  login_otp: () => m['settings.email_templates.type_login_otp'](),
}

const SOURCE_LABELS: Record<string, () => string> = {
  tenant: () => m['settings.email_templates.source_tenant'](),
  global: () => m['settings.email_templates.source_global'](),
  builtin: () => m['settings.email_templates.source_builtin'](),
}

const SOURCE_BADGE_CLASSES: Record<string, string> = {
  tenant: 'border-patina-deep text-patina-deep',
  global: 'border-warning text-warning',
  builtin: 'border-muted-foreground text-muted-foreground',
}

function SourceBadge({ source, testid }: { source: string; testid: string }) {
  return (
    <Badge
      variant="outline"
      className={cn(SOURCE_BADGE_CLASSES[source] ?? SOURCE_BADGE_CLASSES.builtin)}
      data-testid={testid}
    >
      <span className="mr-1 inline-block h-1.5 w-1.5 rounded-full bg-current" />
      {SOURCE_LABELS[source]?.() ?? source}
    </Badge>
  )
}

interface SlotRowProps {
  slot: EmailTemplateSlotResponse
  canManage: boolean
  onViewEdit: () => void
  onDelete: () => void
}

function SlotRow({ slot, canManage, onViewEdit, onDelete }: SlotRowProps) {
  const { templateType } = slot
  return (
    <div
      className="flex flex-wrap items-center gap-x-4 gap-y-1 py-2.5"
      data-testid={`email-template-slot-${templateType}`}
    >
      {slot.locale ? (
        <span className="font-mono text-xs text-muted-foreground">{slot.locale}</span>
      ) : (
        <span className="text-xs text-muted-foreground">
          {m['settings.email_templates.slot_default_locale']()}
        </span>
      )}
      <SourceBadge source={slot.source} testid={`email-template-slot-${templateType}-source`} />
      {slot.updatedAt && (
        <span
          className="text-xs text-muted-foreground"
          data-testid={`email-template-slot-${templateType}-updated-at`}
        >
          {m['settings.email_templates.updated_at_label']()}: {formatDateTimeShort(slot.updatedAt)}
        </span>
      )}
      <span className="min-w-0 flex-1 truncate text-sm" title={slot.effective.subject}>
        {slot.effective.subject}
      </span>
      <div className="flex gap-2">
        <Button
          variant="ghost"
          size="sm"
          onClick={onViewEdit}
          data-testid={`email-template-slot-${templateType}-edit-button`}
        >
          {canManage ? m['common.edit']() : m['settings.email_templates.view_button']()}
        </Button>
        {slot.source === 'tenant' && (
          <Button
            variant="ghost"
            size="sm"
            disabled={!canManage}
            title={!canManage ? m['settings.email_templates.edit_disabled_title']() : undefined}
            onClick={onDelete}
            data-testid={`email-template-slot-${templateType}-delete-button`}
          >
            {m['common.delete']()}
          </Button>
        )}
      </div>
    </div>
  )
}

interface TypeCardProps {
  kind: string
  slots: EmailTemplateSlotResponse[]
  canManage: boolean
  onEditSlot: (slot: EmailTemplateSlotResponse) => void
  onAddVariant: () => void
  onDeleteSlot: (slot: EmailTemplateSlotResponse) => void
}

function TypeCard({
  kind,
  slots,
  canManage,
  onEditSlot,
  onAddVariant,
  onDeleteSlot,
}: TypeCardProps) {
  return (
    <Card data-testid={`email-template-card-${kind}`}>
      <CardHeader>
        <CardTitle className="text-[15px] font-semibold">{KIND_LABELS[kind]?.() ?? kind}</CardTitle>
        <CardAction>
          <Button
            variant="outline"
            size="sm"
            disabled={!canManage}
            title={!canManage ? m['settings.email_templates.edit_disabled_title']() : undefined}
            onClick={onAddVariant}
            data-testid={`email-template-card-${kind}-add-variant-button`}
          >
            {m['settings.email_templates.add_variant_button']()}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent className="divide-y pt-0">
        {slots.map((slot) => (
          <SlotRow
            key={slot.templateType}
            slot={slot}
            canManage={canManage}
            onViewEdit={() => onEditSlot(slot)}
            onDelete={() => onDeleteSlot(slot)}
          />
        ))}
      </CardContent>
    </Card>
  )
}

interface EditorTarget {
  mode: 'edit' | 'new-variant'
  kind: string
  locale: string | null
  templateType: string
  seed: EmailTemplateContent
}

export interface EmailTemplatesPanelProps {
  realmId: string
  canManage: boolean
}

export function EmailTemplatesPanel({ realmId, canManage }: EmailTemplatesPanelProps) {
  const queryClient = useQueryClient()
  const { data, isLoading, error, refetch, isFetching } = useQuery(
    emailTemplatesQueryOptions(realmId)
  )

  const [editorTarget, setEditorTarget] = useState<EditorTarget | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<EmailTemplateSlotResponse | null>(null)

  const deleteMutation = useMutation({
    mutationFn: async (templateType: string) => {
      const response = await deleteEmailTemplate({ path: { templateType } })
      if (response.error) {
        // 404 = the tenant row was concurrently deleted: the end state is
        // already achieved, so resolve as success (idempotent delete).
        if (response.response?.status === 404) return null
        throwWithStatus(response)
      }
      return response.data
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.emailTemplates(realmId) })
      toast.success(m['settings.email_templates.delete_success']())
    },
    // Errors keep the confirm state open so the admin can retry or cancel.
    onError: (mutationError: unknown) => {
      toast.error(resolveSaveErrorToast(mutationError))
    },
  })

  if (isLoading) {
    return (
      <div className="text-sm text-muted-foreground" data-testid="email-templates-loading">
        {m['settings.email_templates.loading']()}
      </div>
    )
  }

  // Only a first-load failure replaces the panel: a failed background refetch
  // keeps the last data — replacing it would unmount an open delete-result
  // dialog behind an error the refresh itself caused.
  if (error && data === undefined) {
    return (
      <Alert variant="destructive" data-testid="email-templates-error">
        <AlertCircle className="h-4 w-4" />
        <AlertTitle>{m['settings.email_templates.error']()}</AlertTitle>
        <AlertDescription className="space-y-2">
          <p>{getErrorMessage(error)}</p>
          <Button
            variant="outline"
            size="sm"
            onClick={() => refetch()}
            data-testid="email-templates-retry"
          >
            {m['common.retry']()}
          </Button>
        </AlertDescription>
      </Alert>
    )
  }

  const slots = data ?? []
  // Group by kind preserving the response's fixed order — no reordering, no
  // filtering: the type set is the list contract's, and a second client-side
  // kind list is exactly what would drift from the server.
  const kinds: string[] = []
  const slotsByKind = new Map<string, EmailTemplateSlotResponse[]>()
  for (const slot of slots) {
    const group = slotsByKind.get(slot.kind)
    if (group) {
      group.push(slot)
    } else {
      slotsByKind.set(slot.kind, [slot])
      kinds.push(slot.kind)
    }
  }

  const closeDeleteDialog = () => {
    setDeleteTarget(null)
    deleteMutation.reset()
  }

  // data === null marks the concurrent-404 path (the 404 body carries no
  // fallback payload): read the refreshed list — the same slot for a base-slot
  // delete; a deleted variant falls back to its kind's base slot, an
  // approximation of the five-level lookup the list can never show.
  const concurrentSlot =
    deleteTarget && deleteMutation.data === null
      ? (slots.find((slot) => slot.templateType === deleteTarget.templateType) ??
        slots.find((slot) => slot.kind === deleteTarget.kind && slot.locale == null))
      : undefined
  const fallbackData = deleteMutation.data ?? null
  const fallbackSource = fallbackData ? fallbackData.fallbackSource : concurrentSlot?.source
  const fallbackSubject = fallbackData
    ? fallbackData.fallbackContent.subject
    : concurrentSlot?.effective.subject

  return (
    <section className="space-y-6" data-testid="email-templates-panel">
      <div className="space-y-1">
        <h3 className="text-[15px] font-semibold">{m['settings.email_templates.title']()}</h3>
        <p className="text-sm text-muted-foreground">
          {m['settings.email_templates.description']()}
        </p>
        {!canManage && (
          <p className="text-xs text-muted-foreground">
            {m['settings.email_templates.edit_disabled_title']()}
          </p>
        )}
      </div>

      {kinds.map((kind) => (
        <TypeCard
          key={kind}
          kind={kind}
          slots={slotsByKind.get(kind) ?? []}
          canManage={canManage}
          onEditSlot={(slot) =>
            setEditorTarget({
              mode: 'edit',
              kind: slot.kind,
              locale: slot.locale ?? null,
              templateType: slot.templateType,
              // Seed with `effective` (not `builtinDefault`): customization
              // starts from what recipients currently get.
              seed: slot.effective,
            })
          }
          onAddVariant={() => {
            // The base slot's effective is the closest client-visible
            // approximation — the true per-locale effective needs the server's
            // five-level lookup.
            const base = slotsByKind.get(kind)?.find((slot) => slot.locale == null)
            setEditorTarget({
              mode: 'new-variant',
              kind,
              locale: null,
              templateType: '',
              seed: base?.effective ?? { subject: '', text: '', html: '' },
            })
          }}
          onDeleteSlot={(slot) => {
            deleteMutation.reset()
            setDeleteTarget(slot)
          }}
        />
      ))}

      {/* Key-remount per target: switching slots resets the draft. */}
      {editorTarget && (
        <EmailTemplateEditorDialog
          key={editorTarget.mode + ':' + (editorTarget.templateType || editorTarget.kind)}
          realmId={realmId}
          canManage={canManage}
          mode={editorTarget.mode}
          kind={editorTarget.kind}
          locale={editorTarget.locale}
          templateType={editorTarget.templateType}
          seed={editorTarget.seed}
          onClose={() => setEditorTarget(null)}
        />
      )}

      <AlertDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) closeDeleteDialog()
        }}
      >
        <AlertDialogContent data-testid="email-template-delete-dialog">
          {!deleteMutation.isSuccess ? (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {m['settings.email_templates.delete_dialog_title']()}
                </AlertDialogTitle>
                {/* The confirm copy states the fallback ORDER only: global rows
                    aren't in the list response, so a client-side prediction of the
                    concrete source would be wrong — the DELETE response states the
                    concrete outcome. */}
                <AlertDialogDescription>
                  {deleteTarget?.locale
                    ? m['settings.email_templates.delete_dialog_variant_description']()
                    : m['settings.email_templates.delete_dialog_description']()}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel
                  onClick={closeDeleteDialog}
                  disabled={deleteMutation.isPending}
                  data-testid="email-template-delete-dialog-cancel-button"
                >
                  {m['common.cancel']()}
                </AlertDialogCancel>
                {/* preventDefault keeps the dialog open through the mutation —
                    the fallback result state below takes over on success. */}
                <AlertDialogAction
                  onClick={(event) => {
                    event.preventDefault()
                    if (deleteTarget) deleteMutation.mutate(deleteTarget.templateType)
                  }}
                  disabled={deleteMutation.isPending}
                  data-testid="email-template-delete-dialog-confirm-button"
                >
                  {m['common.delete']()}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          ) : (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  {m['settings.email_templates.delete_dialog_fallback_title']()}
                </AlertDialogTitle>
                <AlertDialogDescription asChild>
                  <div className="space-y-2 pt-2">
                    {/* Suppress the fallback while the post-delete refetch is in
                        flight: the list cache still holds the pre-delete rows,
                        which would present the just-deleted row as its own
                        fallback. */}
                    {(deleteMutation.data !== null || !isFetching) && (
                      <>
                        {fallbackSource && (
                          <SourceBadge
                            source={fallbackSource}
                            testid="email-template-delete-dialog-fallback-source"
                          />
                        )}
                        {fallbackSubject && (
                          <p
                            className="text-sm"
                            data-testid="email-template-delete-dialog-fallback-subject"
                          >
                            {fallbackSubject}
                          </p>
                        )}
                      </>
                    )}
                  </div>
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogAction onClick={closeDeleteDialog}>
                  {m['common.close']()}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </section>
  )
}
