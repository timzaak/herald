import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { getErrorMessage } from '@/lib/error-utils'
import { useEffect, useState } from 'react'
import { z } from 'zod'
import { toast } from 'sonner'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Switch } from '@/components/ui/switch'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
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
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import { useStore } from '@tanstack/react-form'
import { TextareaField } from '@/components/shared/form-fields/textarea-field'
import { TextField } from '@/components/shared/form-fields/text-field'
import { ConfirmDialog } from '@/components/shared'
import { MarkdownContent } from '@/components/legal/MarkdownContent'
import {
  legalAdminAgreementsQueryOptions,
  legalDraftQueryOptions,
  legalSettingsQueryOptions,
  legalVersionQueryOptions,
  queryKeys,
  publishFromDraftMutation,
  revertToDefaultAgreementMutation,
  saveDraftMutation,
  discardDraftMutation,
  updateLegalSettingsMutation,
} from '@/data/query-options'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { m } from '@/paraglide/messages'
import { formatDate } from '@/lib/date-utils'
import { AlertCircle } from 'lucide-react'
import type { AdminAgreementView, AgreementType } from '@/lib/api-generated'

// Module-level: must keep a stable identity across re-renders.
const EMPTY_PUBLISH_VALUES = {
  versionLabel: '',
  contentEn: '',
  mode: 'full_text' as const,
  externalUrl: '',
}

const publishSchema = z
  .object({
    versionLabel: z.string().max(100, {
      error: () => m['settings.legal.version_label_max_length'](),
    }),
    contentEn: z.string(),
    mode: z.enum(['full_text', 'link']),
    externalUrl: z.string().max(2048),
  })
  .refine((value) => value.mode !== 'full_text' || value.contentEn.trim().length > 0, {
    error: () => m['settings.legal.content_required'](),
    path: ['contentEn'],
  })
  .refine(
    (value) => {
      if (value.mode !== 'link') return true
      try {
        const url = new URL(value.externalUrl)
        return ['http:', 'https:'].includes(url.protocol)
      } catch {
        return false
      }
    },
    { error: () => m['settings.legal.external_url_required'](), path: ['externalUrl'] }
  )

const SUPPORTED_LOCALES = ['en'] as const

// Agreement bodies are locale-keyed ({ en: '...' }); read the English text shared by
// draft seeding, platform-default prefill, and the past-version dialog.
function contentEnOf(content: unknown): string {
  return typeof content === 'object' && content !== null
    ? String((content as Record<string, unknown>).en ?? '')
    : ''
}

function getAgreementTitle(agreementType: AgreementType): string {
  if (agreementType === 'terms_of_service') {
    return m['legal.terms_of_service']()
  }
  if (agreementType === 'privacy_policy') {
    return m['legal.privacy_policy']()
  }
  return agreementType
}

function SourceBadge({ source }: { source: 'default' | 'custom' }) {
  const isCustom = source === 'custom'
  return (
    <Badge variant={isCustom ? 'secondary' : 'default'} data-testid={`source-badge-${source}`}>
      {isCustom ? m['settings.legal.source_custom']() : m['settings.legal.source_default']()}
    </Badge>
  )
}

function HistoryTable({
  view,
  onView,
}: {
  view: AdminAgreementView
  onView: (entry: AdminAgreementView['history'][number]) => void
}) {
  if (view.history.length === 0) {
    return (
      <p
        className="text-sm text-muted-foreground"
        data-testid={`legal-history-empty-${view.agreement_type}`}
      >
        {m['settings.legal.history_empty']()}
      </p>
    )
  }

  return (
    <Table data-testid={`legal-history-table-${view.agreement_type}`}>
      <TableHeader>
        <TableRow>
          <TableHead>{m['settings.legal.history_version']()}</TableHead>
          <TableHead>{m['settings.legal.version_label_label']()}</TableHead>
          <TableHead>{m['settings.legal.history_source']()}</TableHead>
          <TableHead>{m['settings.legal.history_effective_date']()}</TableHead>
          <TableHead className="sr-only">{m['settings.legal.history_view_button']()}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {view.history.map((entry) => (
          <TableRow
            key={entry.version_id}
            data-testid={`legal-history-row-${view.agreement_type}-${entry.version_id}`}
          >
            <TableCell>{entry.version_no}</TableCell>
            <TableCell>{entry.version_label ?? '-'}</TableCell>
            <TableCell>
              <SourceBadge source={entry.source} />
            </TableCell>
            <TableCell>{formatDate(entry.effective_at)}</TableCell>
            <TableCell>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => onView(entry)}
                data-testid={`legal-history-view-button-${view.agreement_type}-${entry.version_id}`}
              >
                {m['settings.legal.history_view_button']()}
              </Button>
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  )
}

function AgreementCard({
  view,
  realmId,
  canManage,
}: {
  view: AdminAgreementView
  realmId: string
  canManage: boolean
}) {
  const [revertOpen, setRevertOpen] = useState(false)
  const [discardOpen, setDiscardOpen] = useState(false)
  // Publishing mints an immutable version and requires every tenant user to
  // re-consent — confirm first, same treatment as revert/discard.
  const [publishOpen, setPublishOpen] = useState(false)
  const [previewOpen, setPreviewOpen] = useState(false)
  const [activeVersion, setActiveVersion] = useState<{
    versionId: string
    versionNo: number
  } | null>(null)
  const agreementType = view.agreement_type
  const title = getAgreementTitle(agreementType)

  // Draft state per (realm, agreement_type); null = nothing staged (404).
  const { data: draft } = useQuery(legalDraftQueryOptions(realmId, agreementType))

  // Platform-default realms get the effective (platform) body as prefill; custom-source
  // realms do NOT (publish mints an immutable version + reconsent). The latch suppresses
  // prefill after publish: draft-null can resolve while view.source is still stale 'default'.
  const [prefillSuppressed, setPrefillSuppressed] = useState(false)

  const shouldPrefillDefault =
    canManage && !prefillSuppressed && view.source === 'default' && draft === null
  const { data: defaultVersion } = useQuery({
    ...legalVersionQueryOptions(realmId, view.current_version.version_id),
    enabled: shouldPrefillDefault,
  })

  // Lazy full-body fetch of a past version, gated on the opened history row.
  const { data: activeVersionDetail, isLoading: isLoadingVersion } = useQuery({
    ...legalVersionQueryOptions(realmId, activeVersion?.versionId ?? ''),
    enabled: !!activeVersion,
  })

  const saveDraft = useFormMutation({
    mutationFn: (data: {
      contentEn: string
      versionLabel: string
      mode: 'full_text' | 'link'
      externalUrl: string
    }) => {
      const content: Record<string, string> = {}
      if (data.contentEn.trim()) {
        content[SUPPORTED_LOCALES[0]] = data.contentEn.trim()
      }
      return saveDraftMutation(realmId, agreementType, {
        content,
        version_label: data.versionLabel.trim() || null,
        mode: data.mode,
        external_url: data.mode === 'link' ? data.externalUrl.trim() : null,
      })
    },
    getSuccessMessage: () => m['settings.legal.draft_saved_success'](),
    invalidateQueries: [queryKeys.legalDraft(realmId, agreementType)],
  })

  // Publish: backend reads the staged draft, mints a new immutable version (reconsent),
  // and clears it. version_label override lets the admin adjust the label at publish time.
  const publish = useFormMutation({
    mutationFn: (versionLabel: string | null) =>
      publishFromDraftMutation(realmId, agreementType, versionLabel),
    getSuccessMessage: () => m['settings.legal.publish_success'](),
    invalidateQueries: [
      queryKeys.legalAdminAgreements(realmId),
      queryKeys.legalAgreements(realmId),
      queryKeys.consentStatus(realmId),
      queryKeys.legalDraft(realmId, agreementType),
    ],
    onSuccess: () => {
      form.reset({ versionLabel: '', contentEn: '', mode: 'full_text', externalUrl: '' })
      setPrefillSuppressed(true)
    },
  })

  const revert = useFormMutation({
    mutationFn: () => revertToDefaultAgreementMutation(realmId, agreementType),
    getSuccessMessage: () => m['settings.legal.revert_success'](),
    invalidateQueries: [
      queryKeys.legalAdminAgreements(realmId),
      queryKeys.legalAgreements(realmId),
      queryKeys.consentStatus(realmId),
    ],
    onSuccess: () => setRevertOpen(false),
  })

  const discard = useFormMutation({
    mutationFn: () => discardDraftMutation(realmId, agreementType),
    getSuccessMessage: () => m['settings.legal.discard_draft_success'](),
    invalidateQueries: [queryKeys.legalDraft(realmId, agreementType)],
    onSuccess: () => {
      setDiscardOpen(false)
      form.reset({ versionLabel: '', contentEn: '', mode: 'full_text', externalUrl: '' })
    },
  })

  // Reference must be stable: a fresh inline literal resets a PRISTINE form
  // on every re-render — opening the publish confirm dialog wiped the seeded
  // template before it could be published.
  const form = useAppForm({
    schema: publishSchema,
    defaultValues: EMPTY_PUBLISH_VALUES,
    onSubmit: async () => {
      // No direct submit: Publish/Save Draft call handleSubmit() then route to the right mutation.
    },
  })

  // Seed only while pristine (isDirty guard): a late/background draft resolution must never
  // wipe in-flight edits. Publish/discard reset explicitly in onSuccess, clearing isDirty.
  const isFormDirty = useStore(form.store, (state) => state.isDirty)
  useEffect(() => {
    if (isFormDirty) return
    const seed = draft ?? (shouldPrefillDefault ? defaultVersion : undefined)
    if (seed) {
      // keepDefaultValues: reset() otherwise replaces options.defaultValues with the
      // seed, and the next render's update() then resets the pristine form back to
      // EMPTY_PUBLISH_VALUES — wiping the seed before Publish can read it.
      form.reset(
        {
          versionLabel: seed.version_label ?? '',
          contentEn: contentEnOf(seed.content),
          mode: seed.mode ?? view.current_version.mode ?? 'full_text',
          externalUrl: seed.external_url ?? '',
        },
        { keepDefaultValues: true }
      )
    }
    // form is stable across renders; the seed derives from draft/defaultVersion.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draft, isFormDirty, defaultVersion, shouldPrefillDefault])

  async function handlePublish() {
    await form.handleSubmit()
    if (!form.state.isValid) return
    const { contentEn, versionLabel, mode, externalUrl } = form.state.values
    await saveDraft.mutate({ contentEn, versionLabel, mode, externalUrl })
    await publish.mutate(versionLabel.trim() || null)
    setPublishOpen(false)
  }

  async function handleSaveDraft() {
    await form.handleSubmit()
    if (!form.state.isValid) return
    const { contentEn, versionLabel, mode, externalUrl } = form.state.values
    await saveDraft.mutate({ contentEn, versionLabel, mode, externalUrl })
  }

  async function handleRevert() {
    await revert.mutate(undefined)
  }

  async function handleDiscard() {
    await discard.mutate(undefined)
  }

  return (
    <Card data-testid={`legal-agreement-card-${agreementType}`}>
      <CardHeader>
        <div className="flex items-center justify-between gap-4">
          <CardTitle data-testid={`legal-agreement-title-${agreementType}`}>{title}</CardTitle>
          <div className="flex gap-2">
            <Badge
              variant="outline"
              data-testid={`mode-badge-${view.current_version.mode ?? 'full_text'}`}
            >
              {view.current_version.mode === 'link'
                ? m['settings.legal.mode_link']()
                : m['settings.legal.mode_full_text']()}
            </Badge>
            <SourceBadge source={view.source} />
          </div>
        </div>
        <CardDescription data-testid={`legal-agreement-meta-${agreementType}`}>
          {m['settings.legal.version_no_label']()}: {view.current_version.version_no} •{' '}
          {m['settings.legal.effective_date_label']()}:{' '}
          {formatDate(view.current_version.effective_at)}
        </CardDescription>
      </CardHeader>

      <CardContent className="space-y-6">
        {canManage && shouldPrefillDefault && (
          <Alert data-testid={`legal-default-prefill-hint-${agreementType}`}>
            <AlertCircle className="h-4 w-4" />
            <AlertDescription>{m['settings.legal.default_prefill_hint']()}</AlertDescription>
          </Alert>
        )}
        {canManage ? (
          <AppForm>
            <form
              id={`legal-publish-form-${agreementType}`}
              onSubmit={(e) => {
                e.preventDefault()
                void handleSaveDraft()
              }}
              className="space-y-4"
            >
              <TextField
                form={form}
                name="versionLabel"
                label={m['settings.legal.version_label_label']()}
                inputId={`legal-version-label-${agreementType}`}
                dataTestId={`legal-version-label-input-${agreementType}`}
                disabled={saveDraft.isSubmitting || publish.isSubmitting}
                placeholder={m['settings.legal.version_label_placeholder']()}
              />
              <form.Field name="mode">
                {(field) => (
                  <label className="grid gap-2 text-sm font-medium">
                    {m['settings.legal.mode_label']()}
                    <select
                      value={field.state.value}
                      onChange={(event) =>
                        field.handleChange(event.target.value as 'full_text' | 'link')
                      }
                      className="h-9 rounded-md border bg-background px-3"
                      data-testid={`legal-mode-select-${agreementType}`}
                    >
                      <option value="full_text">{m['settings.legal.mode_full_text']()}</option>
                      <option value="link">{m['settings.legal.mode_link']()}</option>
                    </select>
                  </label>
                )}
              </form.Field>
              <form.Subscribe
                selector={(state) => state.values.mode}
                children={(mode) =>
                  mode === 'link' ? (
                    <TextField
                      form={form}
                      name="externalUrl"
                      label={m['settings.legal.external_url_label']()}
                      inputId={`legal-external-url-${agreementType}`}
                      dataTestId={`legal-external-url-input-${agreementType}`}
                      disabled={saveDraft.isSubmitting || publish.isSubmitting}
                      placeholder={m['settings.legal.external_url_placeholder']()}
                    />
                  ) : (
                    <TextareaField
                      form={form}
                      name="contentEn"
                      label={m['settings.legal.content_en_label']()}
                      inputId={`legal-content-en-${agreementType}`}
                      dataTestId={`legal-content-en-input-${agreementType}`}
                      disabled={saveDraft.isSubmitting || publish.isSubmitting}
                      rows={6}
                      helpText={m['settings.legal.content_help']()}
                    />
                  )
                }
              />
              <div className="flex flex-wrap gap-2">
                <Button
                  type="submit"
                  variant="outline"
                  disabled={saveDraft.isSubmitting || publish.isSubmitting}
                  data-testid={`legal-save-draft-button-${agreementType}`}
                >
                  {saveDraft.isSubmitting
                    ? m['settings.legal.saving_draft_button']()
                    : m['settings.legal.save_draft_button']()}
                </Button>
                <form.Subscribe
                  selector={(state) => ({
                    contentEn: state.values.contentEn,
                    mode: state.values.mode,
                  })}
                  children={({ contentEn, mode }) => (
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => setPreviewOpen(true)}
                      disabled={publish.isSubmitting || mode === 'link' || !contentEn?.trim()}
                      data-testid={`legal-preview-button-${agreementType}`}
                    >
                      {m['settings.legal.preview_button']()}
                    </Button>
                  )}
                />
                <Button
                  type="button"
                  onClick={() => setPublishOpen(true)}
                  disabled={saveDraft.isSubmitting || publish.isSubmitting}
                  data-testid={`legal-publish-button-${agreementType}`}
                >
                  {publish.isSubmitting
                    ? m['settings.legal.publishing_button']()
                    : m['settings.legal.publish_from_draft_button']()}
                </Button>
                {draft && (
                  <Button
                    type="button"
                    variant="ghost"
                    onClick={() => setDiscardOpen(true)}
                    disabled={discard.isSubmitting}
                    data-testid={`legal-discard-draft-button-${agreementType}`}
                  >
                    {discard.isSubmitting
                      ? m['settings.legal.discarding_draft_button']()
                      : m['settings.legal.discard_draft_button']()}
                  </Button>
                )}
              </div>
            </form>
          </AppForm>
        ) : (
          <p
            className="text-sm text-muted-foreground"
            data-testid={`legal-agreement-view-only-${agreementType}`}
          >
            {m['settings.legal.view_only_notice']()}
          </p>
        )}

        {canManage && view.source === 'custom' && (
          <div>
            <Button
              variant="outline"
              onClick={() => setRevertOpen(true)}
              disabled={revert.isSubmitting}
              data-testid={`legal-revert-button-${agreementType}`}
            >
              {revert.isSubmitting
                ? m['settings.legal.reverting_button']()
                : m['settings.legal.revert_button']()}
            </Button>
          </div>
        )}

        <div>
          <h4
            className="text-sm font-medium mb-2"
            data-testid={`legal-history-title-${agreementType}`}
          >
            {m['settings.legal.history_title']()}
          </h4>
          <HistoryTable
            view={view}
            onView={(entry) =>
              setActiveVersion({ versionId: entry.version_id, versionNo: entry.version_no })
            }
          />
        </div>

        {/* Preview dialog: renders the current textarea value as Markdown using
            the same renderer the public agreement page uses. Pure client-side. */}
        <Dialog open={previewOpen} onOpenChange={setPreviewOpen}>
          <DialogContent
            className="max-w-3xl max-h-[85vh] overflow-y-auto"
            data-testid={`legal-preview-dialog-${agreementType}`}
          >
            <DialogHeader>
              <DialogTitle>{title}</DialogTitle>
            </DialogHeader>
            <MarkdownContent
              content={form.state.values.contentEn || m['settings.legal.preview_empty']()}
            />
          </DialogContent>
        </Dialog>

        {/* Past-version dialog: shows the full body of a selected history entry,
            fetched on demand (the history list only carries summaries). Renders
            with the same Markdown renderer as the preview dialog. */}
        <Dialog
          open={!!activeVersion}
          onOpenChange={(open) => {
            if (!open) setActiveVersion(null)
          }}
        >
          <DialogContent
            className="max-w-3xl max-h-[85vh] overflow-y-auto"
            data-testid={`legal-version-dialog-${agreementType}`}
          >
            <DialogHeader>
              <DialogTitle>
                {activeVersion
                  ? m['settings.legal.version_dialog_title']({ versionNo: activeVersion.versionNo })
                  : ''}
              </DialogTitle>
            </DialogHeader>
            {isLoadingVersion || !activeVersionDetail ? (
              <p className="text-sm text-muted-foreground">
                {m['settings.legal.version_dialog_loading']()}
              </p>
            ) : (
              <MarkdownContent content={contentEnOf(activeVersionDetail.content)} />
            )}
          </DialogContent>
        </Dialog>

        <ConfirmDialog
          open={publishOpen}
          onOpenChange={setPublishOpen}
          title={m['settings.legal.publish_confirm_dialog_title']()}
          description={m['settings.legal.publish_confirm_dialog_description']({ type: title })}
          onConfirm={() => {
            void handlePublish().catch(() => {})
          }}
          confirmLabel={m['settings.legal.publish_from_draft_button']()}
          pendingLabel={m['settings.legal.publishing_button']()}
          cancelLabel={m['common.cancel']()}
          isPending={publish.isSubmitting}
          preventCloseOnConfirm
          confirmClassName=""
          confirmTestId={`legal-publish-confirm-${agreementType}`}
        />

        <AlertDialog open={revertOpen} onOpenChange={setRevertOpen}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle data-testid={`legal-revert-dialog-title-${agreementType}`}>
                {m['settings.legal.revert_dialog_title']()}
              </AlertDialogTitle>
              <AlertDialogDescription
                data-testid={`legal-revert-dialog-description-${agreementType}`}
              >
                {m['settings.legal.revert_dialog_description']()}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel
                onClick={() => setRevertOpen(false)}
                disabled={revert.isSubmitting}
                data-testid={`legal-revert-cancel-${agreementType}`}
              >
                {m['common.cancel']()}
              </AlertDialogCancel>
              <AlertDialogAction
                onClick={handleRevert}
                disabled={revert.isSubmitting}
                data-testid={`legal-revert-confirm-${agreementType}`}
              >
                {revert.isSubmitting
                  ? m['settings.legal.reverting_button']()
                  : m['settings.legal.revert_button']()}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={discardOpen} onOpenChange={setDiscardOpen}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle data-testid={`legal-discard-draft-dialog-title-${agreementType}`}>
                {m['settings.legal.discard_draft_dialog_title']()}
              </AlertDialogTitle>
              <AlertDialogDescription
                data-testid={`legal-discard-draft-dialog-description-${agreementType}`}
              >
                {m['settings.legal.discard_draft_dialog_description']()}
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel
                onClick={() => setDiscardOpen(false)}
                disabled={discard.isSubmitting}
                data-testid={`legal-discard-draft-cancel-${agreementType}`}
              >
                {m['common.cancel']()}
              </AlertDialogCancel>
              <AlertDialogAction
                onClick={handleDiscard}
                disabled={discard.isSubmitting}
                data-testid={`legal-discard-draft-confirm-${agreementType}`}
              >
                {discard.isSubmitting
                  ? m['settings.legal.discarding_draft_button']()
                  : m['settings.legal.discard_draft_button']()}
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </CardContent>
    </Card>
  )
}

// Realm-wide legal consent gate. Disabling keeps consent records and published
// versions; users who signed up while off consent at first login after re-enabling.
function LegalConsentSwitchCard({ realmId, canManage }: { realmId: string; canManage: boolean }) {
  const queryClient = useQueryClient()
  const { data, error } = useQuery(legalSettingsQueryOptions(realmId))
  // Fail-open on read failure (mirrors the backend); the load-error hint keeps the failure visible.
  const enabled = data?.enabled ?? true
  // Confirm intent before applying: this switch changes every registration and
  // login entrance of the whole realm the moment it is saved.
  const [pendingEnabled, setPendingEnabled] = useState<boolean | null>(null)

  // Bare useMutation: the shared useFormMutation always toasts success, which the switch must not.
  const updateMutation = useMutation({
    mutationFn: (next: boolean) => updateLegalSettingsMutation(realmId, next),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.legalSettings(realmId) })
    },
    onError: (error) => toast.error(getErrorMessage(error)),
  })

  return (
    <Card data-testid="legal-consent-switch-card">
      <CardHeader>
        <CardTitle className="text-base">{m['settings.legal.switch_title']()}</CardTitle>
        <CardDescription>{m['settings.legal.switch_description']()}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="flex items-center gap-3">
          <Switch
            checked={enabled}
            onCheckedChange={setPendingEnabled}
            disabled={!canManage || updateMutation.isPending}
            data-testid="legal-consent-switch"
          />
          <span className="text-sm text-muted-foreground" data-testid="legal-consent-switch-state">
            {enabled
              ? m['settings.legal.switch_state_enabled']()
              : m['settings.legal.switch_state_disabled']()}
          </span>
        </div>
        {error && (
          <p
            className="text-xs text-muted-foreground"
            data-testid="legal-consent-switch-load-error"
          >
            {m['settings.legal.switch_load_error']()}
          </p>
        )}
        {!enabled && (
          <Alert data-testid="legal-consent-switch-off-notice">
            <AlertCircle className="h-4 w-4" />
            <AlertDescription>{m['settings.legal.switch_off_notice']()}</AlertDescription>
          </Alert>
        )}
      </CardContent>

      <ConfirmDialog
        open={pendingEnabled !== null}
        onOpenChange={(open) => {
          if (!open) setPendingEnabled(null)
        }}
        title={m['settings.legal.switch_confirm_title']()}
        description={
          pendingEnabled
            ? m['settings.legal.switch_confirm_body_enabled']()
            : m['settings.legal.switch_confirm_body_disabled']()
        }
        confirmLabel={m['settings.legal.switch_confirm_apply']()}
        cancelLabel={m['common.cancel']()}
        isPending={updateMutation.isPending}
        confirmClassName=""
        contentTestId="legal-consent-confirm-dialog"
        cancelTestId="legal-consent-confirm-cancel"
        confirmTestId="legal-consent-confirm-apply"
        onConfirm={() => {
          if (pendingEnabled !== null) updateMutation.mutate(pendingEnabled)
          setPendingEnabled(null)
        }}
      />
    </Card>
  )
}

export function LegalAgreementTab({ realmId, canManage }: { realmId: string; canManage: boolean }) {
  const { data, isLoading, error, refetch } = useQuery(legalAdminAgreementsQueryOptions(realmId))

  if (isLoading) {
    return (
      <div className="text-sm text-muted-foreground" data-testid="legal-agreements-loading">
        {m['settings.legal.loading']()}
      </div>
    )
  }

  if (error) {
    return (
      <Alert variant="destructive" data-testid="legal-agreements-error">
        <AlertCircle className="h-4 w-4" />
        <AlertTitle>{m['settings.legal.error']()}</AlertTitle>
        <AlertDescription className="space-y-2">
          <p>{getErrorMessage(error)}</p>
          <Button
            variant="outline"
            size="sm"
            onClick={() => refetch()}
            data-testid="legal-agreements-retry"
          >
            {m['settings.legal.error_retry']()}
          </Button>
        </AlertDescription>
      </Alert>
    )
  }

  const agreements = data?.agreements ?? []

  if (agreements.length === 0) {
    return (
      <div className="text-sm text-muted-foreground" data-testid="legal-agreements-empty">
        {m['settings.legal.empty']()}
      </div>
    )
  }

  return (
    <div className="space-y-6" data-testid="legal-agreements-tab">
      {!canManage && (
        <Alert data-testid="legal-agreements-view-only">
          <AlertCircle className="h-4 w-4" />
          <AlertTitle>{m['settings.legal.view_only_title']()}</AlertTitle>
          <AlertDescription>{m['settings.legal.view_only_notice']()}</AlertDescription>
        </Alert>
      )}
      <LegalConsentSwitchCard realmId={realmId} canManage={canManage} />
      {agreements.map((view) => (
        <AgreementCard
          key={view.agreement_type}
          view={view}
          realmId={realmId}
          canManage={canManage}
        />
      ))}
    </div>
  )
}
