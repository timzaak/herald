import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { useAppForm, AppForm } from '@/components/ui/tanstack-form'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { TextField, SwitchField } from '@/components/shared/form-fields'
import { m } from '@/paraglide/messages'
import {
  createExternalMcpResource,
  updateExternalMcpResource,
  type ExternalMcpResourceItem,
} from '@/lib/api-generated'
import {
  buildExternalMcpResourceSchema,
  isScopeToken,
  type ExternalMcpResourceFormValues,
} from '@/lib/schemas/external-mcp-resources'
import { useFormMutation } from '@/hooks/use-form-mutation'
import { queryKeys } from '@/data/query-options'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { X } from 'lucide-react'

interface ExternalMcpResourceDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  realmId: string
  mode: 'create' | 'edit'
  item?: ExternalMcpResourceItem
  existingResourceUris: string[]
  onSuccess: () => void
}

function emptyValues(): ExternalMcpResourceFormValues {
  return { resourceUri: '', displayName: '', scopes: [], enabled: true }
}

function valuesFromItem(item: ExternalMcpResourceItem): ExternalMcpResourceFormValues {
  return {
    resourceUri: item.resourceUri,
    displayName: item.displayName,
    scopes: item.scopes,
    enabled: item.enabled,
  }
}

// Token-at-a-time entry: duplicates, charset-invalid tokens and count
// overflows are rejected at entry (mirrors of the backend's RFC 6749
// validator) so the chip list is always a submit-safe set.
function ScopesInput({ value, onChange }: { value: string[]; onChange: (next: string[]) => void }) {
  const [inputValue, setInputValue] = useState('')
  const [error, setError] = useState<string | null>(null)

  const handleAdd = () => {
    const trimmed = inputValue.trim()
    if (!trimmed) return
    if (value.includes(trimmed)) {
      setError(m['settings.external_mcp.scopes_duplicate']())
      return
    }
    if (value.length >= 32) {
      setError(m['settings.external_mcp.scopes_max']())
      return
    }
    if (!isScopeToken(trimmed)) {
      setError(m['settings.external_mcp.scopes_invalid']())
      return
    }
    setError(null)
    onChange([...value, trimmed])
    setInputValue('')
  }

  return (
    <div className="space-y-2" data-testid="external-mcp-scopes-input">
      {value.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {value.map((scope) => (
            <Badge key={scope} variant="secondary" data-testid="external-mcp-scope-chip">
              <span className="font-mono text-xs">{scope}</span>
              <button
                type="button"
                onClick={() => onChange(value.filter((entry) => entry !== scope))}
                className="ml-1 rounded p-0.5 hover:bg-accent"
                aria-label={m['settings.external_mcp.scopes_remove']({ scope })}
                data-testid={`external-mcp-scope-remove-${scope}`}
              >
                <X className="w-3 h-3" />
              </button>
            </Badge>
          ))}
        </div>
      )}
      <div className="flex gap-2">
        <input
          type="text"
          id="external-mcp-scope-input-field"
          value={inputValue}
          onChange={(e) => {
            setInputValue(e.target.value)
            setError(null)
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault()
              handleAdd()
            }
          }}
          placeholder={m['settings.external_mcp.scopes_placeholder']()}
          className="flex-1 px-3 py-2 rounded-md border border-input bg-background text-sm focus:outline-none focus:ring-2 focus:ring-ring"
          data-testid="external-mcp-scope-input-field"
        />
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={handleAdd}
          disabled={!inputValue.trim()}
          data-testid="external-mcp-scope-add-button"
        >
          {m['settings.external_mcp.scopes_add']()}
        </Button>
      </div>
      {error && (
        <p className="text-sm text-destructive" role="alert" data-testid="external-mcp-scope-error">
          {error}
        </p>
      )}
      <p className="text-xs text-muted-foreground">{m['settings.external_mcp.scopes_help']()}</p>
    </div>
  )
}

// Edit mode keeps the resource URI read-only: the URI is the RFC 8707
// audience bound into issued tokens, so changing the address means
// delete + create.
export function ExternalMcpResourceDialog({
  open,
  onOpenChange,
  realmId,
  mode,
  item,
  existingResourceUris,
  onSuccess,
}: ExternalMcpResourceDialogProps) {
  const isEdit = mode === 'edit'
  const otherResourceUris =
    isEdit && item
      ? existingResourceUris.filter((uri) => uri !== item.resourceUri)
      : existingResourceUris
  const [uriServerError, setUriServerError] = useState<string | null>(null)

  const { isSubmitting, mutate } = useFormMutation({
    mutationFn: async (values: ExternalMcpResourceFormValues) => {
      const response =
        isEdit && item
          ? await updateExternalMcpResource({
              path: { resourceId: item.id },
              body: {
                displayName: values.displayName,
                scopes: values.scopes,
                enabled: values.enabled,
              },
            })
          : await createExternalMcpResource({
              body: {
                resourceUri: values.resourceUri,
                displayName: values.displayName,
                scopes: values.scopes,
                enabled: values.enabled,
              },
            })
      if (response.error) {
        // Attach the HTTP status for onError routing; the response object
        // beats the body's serialized status when a proxy rewrites the body.
        const status = response.response?.status
        throw status ? { ...response.error, status } : response.error
      }
      return response.data
    },
    getSuccessMessage: () =>
      isEdit
        ? m['settings.external_mcp.updated_success']()
        : m['settings.external_mcp.created_success'](),
    invalidateQueries: [queryKeys.externalMcpResources(realmId)],
    onSuccess,
    onError: (error) => {
      const status = resolveApiError(error).status
      // Create-mode 400 = the URI pre-check was stale (the only field the
      // server can still reject); edit-mode 400s cannot be URI errors (the
      // URI is absent from the PUT) and go to the toast instead.
      if (status === 400 && !isEdit) {
        setUriServerError(getErrorMessage(error))
        return
      }
      setUriServerError(null)
      if (status === 401) {
        toast.error(m['settings.config_save_unauthorized']())
        return
      }
      if (status === 403) {
        toast.error(m['settings.config_save_forbidden']())
        return
      }
      toast.error(getErrorMessage(error))
    },
  })

  const form = useAppForm({
    schema: buildExternalMcpResourceSchema(otherResourceUris),
    defaultValues: isEdit && item ? valuesFromItem(item) : emptyValues(),
    onSubmit: async ({ value }) => {
      setUriServerError(null)
      // onError renders the in-dialog feedback; swallow the rethrow so the
      // form does not surface an unhandled rejection on top of it.
      await mutate(value).catch(() => undefined)
    },
  })

  useEffect(() => {
    if (open) {
      form.reset(isEdit && item ? valuesFromItem(item) : emptyValues())
      setUriServerError(null)
    }
    // form.reset is stable; mode/item changes re-seed via the parent's key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, item])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg" data-testid="external-mcp-resource-dialog">
        <DialogHeader>
          <DialogTitle data-testid="external-mcp-resource-dialog-title">
            {isEdit
              ? m['settings.external_mcp.edit_title']()
              : m['settings.external_mcp.create_title']()}
          </DialogTitle>
          <DialogDescription>{m['settings.external_mcp.dialog_description']()}</DialogDescription>
        </DialogHeader>

        <AppForm>
          <form
            onSubmit={(event) => {
              event.preventDefault()
              event.stopPropagation()
              form.handleSubmit()
            }}
            className="space-y-4"
          >
            <TextField
              form={form}
              name="resourceUri"
              label={m['settings.external_mcp.field_resource_uri']()}
              inputId="external-mcp-resource-uri"
              placeholder="https://mcp.example.com"
              dataTestId="external-mcp-uri-input"
              disabled={isEdit}
              helpText={isEdit ? m['settings.external_mcp.resource_uri_immutable']() : undefined}
            />
            {uriServerError && (
              <p
                className="text-sm text-destructive"
                role="alert"
                data-testid="external-mcp-uri-server-error"
              >
                {uriServerError}
              </p>
            )}

            <TextField
              form={form}
              name="displayName"
              label={m['settings.external_mcp.field_display_name']()}
              inputId="external-mcp-display-name"
              dataTestId="external-mcp-display-name-input"
            />

            <form.Field
              name="scopes"
              children={(field) => (
                <div className="space-y-2">
                  <label className="text-sm font-medium" htmlFor="external-mcp-scope-input-field">
                    {m['settings.external_mcp.field_scopes']()}
                  </label>
                  <ScopesInput
                    value={field.state.value}
                    onChange={(next) => field.handleChange(next)}
                  />
                </div>
              )}
            />

            <SwitchField
              form={form}
              name="enabled"
              label={m['settings.external_mcp.field_enabled']()}
              inputId="external-mcp-enabled-switch"
              dataTestId="external-mcp-dialog-enabled-switch"
            />

            <DialogFooter>
              <Button
                type="button"
                onClick={() => onOpenChange(false)}
                variant="outline"
                data-testid="external-mcp-cancel-button"
              >
                {m['common.cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={isSubmitting}
                data-testid="external-mcp-submit-button"
              >
                {isSubmitting
                  ? m['settings.external_mcp.saving']()
                  : isEdit
                    ? m['common.save']()
                    : m['settings.external_mcp.create']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>
    </Dialog>
  )
}
