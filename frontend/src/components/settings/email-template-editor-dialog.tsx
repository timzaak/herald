import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'
import { m } from '@/paraglide/messages'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { resolveSaveErrorToast, throwWithStatus } from '@/lib/settings-mutation-errors'
import {
  previewEmailTemplate,
  upsertEmailTemplate,
  type EmailTemplateContent,
} from '@/lib/api-generated'
import { queryKeys } from '@/data/query-options'

interface TemplateFieldError {
  field: string
  message: string
}

function parseFieldError(error: unknown): TemplateFieldError | null {
  const body = error as { field?: unknown; message?: unknown }
  const field = body?.field
  const message = body?.message
  if (typeof field === 'string' && typeof message === 'string') return { field, message }
  return null
}

function templateFieldError(error: unknown): TemplateFieldError | null {
  if (resolveApiError(error).status !== 400) return null
  return parseFieldError(error)
}

export interface EmailTemplateEditorDialogProps {
  realmId: string
  canManage: boolean
  mode: 'edit' | 'new-variant'
  kind: string
  locale: string | null
  /** Edit mode: the slot's canonical `templateType` (`kind` or `kind:locale`). */
  templateType: string
  seed: EmailTemplateContent
  onClose: () => void
}

export function EmailTemplateEditorDialog({
  realmId,
  canManage,
  mode,
  kind,
  locale,
  templateType,
  seed,
  onClose,
}: EmailTemplateEditorDialogProps) {
  const queryClient = useQueryClient()
  // Local draft only (server-authoritative validation): a client-side schema
  // could only replicate a subset of the backend rules and drift from its
  // messages.
  const [subject, setSubject] = useState(seed.subject)
  const [text, setText] = useState(seed.text)
  const [html, setHtml] = useState(seed.html)

  const isEdit = mode === 'edit'
  // The server is the sole authority on tag validity (a 400 renders inline
  // under the input). Defaulting to 'custom' + empty input is deliberate: a
  // quick-option default could silently target an existing variant slot.
  const [localeChoice, setLocaleChoice] = useState<'en' | 'zh-CN' | 'custom'>('custom')
  const [customLocale, setCustomLocale] = useState('')
  const localeTag = localeChoice === 'custom' ? customLocale : localeChoice
  // Picking an existing variant slot = overwrite save (upsert semantics, last writer wins).
  const saveTarget = isEdit ? templateType : `${kind}:${localeTag}`

  const [fieldError, setFieldError] = useState<TemplateFieldError | null>(null)
  const [previewResult, setPreviewResult] = useState<EmailTemplateContent | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)

  const upsertMutation = useMutation({
    mutationFn: async () => {
      const response = await upsertEmailTemplate({
        path: { templateType: saveTarget },
        body: { subject, text, html },
      })
      if (response.error) throwWithStatus(response)
      return response.data
    },
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: queryKeys.emailTemplates(realmId) })
      toast.success(m['settings.config_saved_success']())
      onClose()
    },
    onError: (error: unknown) => {
      const parsed = templateFieldError(error)
      if (parsed) {
        setFieldError(parsed)
        return
      }
      toast.error(resolveSaveErrorToast(error))
    },
  })

  const previewMutation = useMutation({
    mutationFn: async () => {
      const response = await previewEmailTemplate({
        body: { templateType: saveTarget, content: { subject, text, html } },
      })
      if (response.error) throwWithStatus(response)
      return response.data
    },
    onSuccess: (rendered) => {
      setPreviewError(null)
      setPreviewResult(rendered)
    },
    // Preview failures never toast: a 400 renders as the same field-level
    // inline error as save; other failures stay in the preview area (the
    // preview button itself is the retry).
    onError: (error: unknown) => {
      const parsed = templateFieldError(error)
      if (parsed) {
        setFieldError(parsed)
        return
      }
      setPreviewError(getErrorMessage(error))
    },
  })

  const clearFieldError = (field: string) => {
    if (fieldError?.field === field) setFieldError(null)
  }

  const fieldErrorId = (field: string) => `email-template-editor-dialog-field-error-${field}`

  const fieldErrorAria = (field: string) =>
    fieldError?.field === field
      ? { 'aria-invalid': true, 'aria-describedby': fieldErrorId(field) }
      : {}

  const resetPreview = () => {
    setPreviewResult(null)
    setPreviewError(null)
  }

  const runSave = () => {
    setFieldError(null)
    upsertMutation.mutate()
  }

  const runPreview = () => {
    setFieldError(null)
    setPreviewError(null)
    previewMutation.mutate()
  }

  const readOnly = !canManage

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && upsertMutation.isPending) return
        if (!open) onClose()
      }}
    >
      <DialogContent
        className="sm:max-w-2xl max-h-[85vh] overflow-y-auto"
        data-testid="email-template-editor-dialog"
      >
        <DialogHeader>
          <DialogTitle>
            {isEdit
              ? readOnly
                ? m['settings.email_templates.editor_title_view']()
                : m['settings.email_templates.editor_title_edit']()
              : m['settings.email_templates.editor_title_new_variant']()}
          </DialogTitle>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-2">
            <Label>{m['settings.email_templates.locale_label']()}</Label>
            {isEdit ? (
              // The slot's language is its address — fixed for an existing slot.
              <p
                className="font-mono text-xs pt-1.5"
                data-testid="email-template-editor-dialog-locale-value"
              >
                {locale ?? m['settings.email_templates.slot_default_locale']()}
              </p>
            ) : (
              <div className="space-y-2">
                <Select
                  value={localeChoice}
                  onValueChange={(value) => {
                    setLocaleChoice(value as 'en' | 'zh-CN' | 'custom')
                    resetPreview()
                    clearFieldError('templateType')
                  }}
                  disabled={readOnly}
                >
                  <SelectTrigger
                    className="w-48"
                    data-testid="email-template-editor-dialog-locale-select"
                    {...fieldErrorAria('templateType')}
                  >
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="en">
                      {m['settings.email_templates.locale_option_en']()}
                    </SelectItem>
                    <SelectItem value="zh-CN">
                      {m['settings.email_templates.locale_option_zh_cn']()}
                    </SelectItem>
                    <SelectItem value="custom">
                      {m['settings.email_templates.locale_option_custom']()}
                    </SelectItem>
                  </SelectContent>
                </Select>
                {localeChoice === 'custom' && (
                  <Input
                    value={customLocale}
                    onChange={(event) => {
                      setCustomLocale(event.target.value)
                      resetPreview()
                      clearFieldError('templateType')
                    }}
                    placeholder={m['settings.email_templates.locale_custom_placeholder']()}
                    disabled={readOnly}
                    className="w-48 font-mono text-xs"
                    data-testid="email-template-editor-dialog-custom-locale-input"
                  />
                )}
              </div>
            )}
            {fieldError?.field === 'templateType' && (
              <p
                id={fieldErrorId('templateType')}
                className="text-sm text-destructive"
                role="alert"
                data-testid="email-template-editor-dialog-field-error-templateType"
              >
                {fieldError.message}
              </p>
            )}
          </div>

          <div className="space-y-2">
            <Label htmlFor="email-template-subject-input">
              {m['settings.email_templates.subject_label']()}
            </Label>
            <Input
              id="email-template-subject-input"
              value={subject}
              onChange={(event) => {
                setSubject(event.target.value)
                clearFieldError('subject')
              }}
              disabled={readOnly}
              data-testid="email-template-editor-dialog-subject-input"
              {...fieldErrorAria('subject')}
            />
            {fieldError?.field === 'subject' && (
              <p
                id={fieldErrorId('subject')}
                className="text-sm text-destructive"
                role="alert"
                data-testid="email-template-editor-dialog-field-error-subject"
              >
                {fieldError.message}
              </p>
            )}
          </div>

          <div className="space-y-2">
            <Label htmlFor="email-template-text-input">
              {m['settings.email_templates.text_label']()}
            </Label>
            <Textarea
              id="email-template-text-input"
              value={text}
              onChange={(event) => {
                setText(event.target.value)
                clearFieldError('text')
              }}
              rows={6}
              disabled={readOnly}
              data-testid="email-template-editor-dialog-text-input"
              {...fieldErrorAria('text')}
            />
            {fieldError?.field === 'text' && (
              <p
                id={fieldErrorId('text')}
                className="text-sm text-destructive"
                role="alert"
                data-testid="email-template-editor-dialog-field-error-text"
              >
                {fieldError.message}
              </p>
            )}
          </div>

          <div className="space-y-2">
            <Label htmlFor="email-template-html-input">
              {m['settings.email_templates.html_label']()}
            </Label>
            <Textarea
              id="email-template-html-input"
              value={html}
              onChange={(event) => {
                setHtml(event.target.value)
                clearFieldError('html')
              }}
              rows={10}
              disabled={readOnly}
              className="font-mono text-xs"
              data-testid="email-template-editor-dialog-html-input"
              {...fieldErrorAria('html')}
            />
            {fieldError?.field === 'html' && (
              <p
                id={fieldErrorId('html')}
                className="text-sm text-destructive"
                role="alert"
                data-testid="email-template-editor-dialog-field-error-html"
              >
                {fieldError.message}
              </p>
            )}
          </div>

          {(previewResult || previewError) && (
            <div
              className="space-y-3 rounded-lg border bg-background p-4"
              data-testid="email-template-editor-dialog-preview-section"
            >
              <h4 className="text-sm font-medium">
                {m['settings.email_templates.preview_section_title']()}
              </h4>
              {previewResult && (
                <>
                  <div className="space-y-1">
                    <Label>{m['settings.email_templates.subject_label']()}</Label>
                    <p
                      className="text-sm"
                      data-testid="email-template-editor-dialog-preview-subject"
                    >
                      {previewResult.subject}
                    </p>
                  </div>
                  <div className="space-y-1">
                    <Label>{m['settings.email_templates.text_label']()}</Label>
                    <p
                      className="text-sm whitespace-pre-wrap"
                      data-testid="email-template-editor-dialog-preview-text"
                    >
                      {previewResult.text}
                    </p>
                  </div>
                  <div className="space-y-1">
                    <Label>{m['settings.email_templates.html_label']()}</Label>
                    {/* sandbox="" isolates the rendered email from the admin console;
                        the server already escapes variable values like a real send. */}
                    <iframe
                      sandbox=""
                      srcDoc={previewResult.html}
                      title={m['settings.email_templates.preview_section_title']()}
                      className="w-full h-64 rounded-md border bg-white"
                      data-testid="email-template-editor-dialog-preview-html"
                    />
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {m['settings.email_templates.preview_example_note']()}
                  </p>
                </>
              )}
              {previewError && (
                <p
                  className="text-sm text-destructive"
                  role="alert"
                  data-testid="email-template-editor-dialog-preview-error"
                >
                  {m['settings.email_templates.preview_error']()}: {previewError}
                </p>
              )}
            </div>
          )}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            onClick={onClose}
            disabled={upsertMutation.isPending}
          >
            {m['common.cancel']()}
          </Button>
          <Button
            type="button"
            variant="outline"
            onClick={runPreview}
            disabled={previewMutation.isPending}
            data-testid="email-template-editor-dialog-preview-button"
          >
            {m['settings.email_templates.preview_button']()}
          </Button>
          {canManage && (
            <Button
              type="button"
              onClick={runSave}
              disabled={upsertMutation.isPending}
              data-testid="email-template-editor-dialog-save-button"
            >
              {m['common.save']()}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
