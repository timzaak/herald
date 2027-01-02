import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { useMutation, useQueryClient } from '@tanstack/react-query'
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
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RedirectUrisInput, type UriItem } from '@/components/client-apps/redirect-uris-input'
import { ClientSecretResultDialog } from '@/components/shared/client-secret-result-dialog'
import { getFieldErrorMessage } from '@/lib/form-utils'
import {
  createOAuthClientAppSchema,
  DEFAULT_BROWSER_REFRESH_TTL_SECONDS,
} from '@/lib/schemas/client-app-forms'
import type { CreateClientAppFormData } from '@/lib/schemas/client-app-forms'
import { createClientApp } from '@/lib/api-generated'
import { queryKeys } from '@/data/query-options'
import { getErrorMessage } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'

interface CreateClientAppDialogProps {
  realmId: string
  open: boolean
  onOpenChange: (open: boolean) => void
  onCreated: (clientAppId: string) => void
}

const defaults: CreateClientAppFormData = {
  clientId: '',
  name: '',
  description: '',
  redirectUris: [],
  iconUrl: '',
  enabled: true,
  browserRefreshAbsoluteTtlSeconds: DEFAULT_BROWSER_REFRESH_TTL_SECONDS,
  allowedOrigins: [],
  deviceCodeGrantEnabled: false,
  turnstileEnabled: false,
  turnstileSiteKey: '',
  turnstileSecretKey: '',
  phonePolicy: 'inherit',
  allowPhoneRead: false,
  defaultLocale: '',
}

function toUriItems(uris: string[]): UriItem[] {
  return uris.map((value, index) => ({ id: `uri-${index}`, value, isValid: true }))
}

/**
 * In-place quick-create from the credit-bucket coverage field: coverage may only
 * reference self-created apps, and leaving would lose the in-progress bucket form.
 */
export function CreateClientAppDialog({
  realmId,
  open,
  onOpenChange,
  onCreated,
}: CreateClientAppDialogProps) {
  const queryClient = useQueryClient()
  const [createdSecret, setCreatedSecret] = useState<string | null>(null)

  const mutation = useMutation({
    mutationFn: async (data: CreateClientAppFormData) => {
      // turnstileSecretKey is write-only; omit when empty.
      const { turnstileSecretKey: _secret, ...rest } = data
      const body = {
        ...rest,
        ...(data.turnstileSecretKey ? { turnstileSecretKey: data.turnstileSecretKey } : {}),
      }
      const response = await createClientApp({ body })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: (data) => {
      queryClient.invalidateQueries({ queryKey: queryKeys.clientAppsList(realmId) })
      onCreated(data?.id ?? '')
      if (data?.clientSecret) {
        // One-time secret: acknowledge it in a modal (stays open behind this
        // dialog); closing the secret dialog closes this dialog.
        setCreatedSecret(data.clientSecret)
        return
      }
      toast.success(m['client_apps.created_success']())
      onOpenChange(false)
    },
    onError: (error) => {
      toast.error(getErrorMessage(error))
    },
  })

  const form = useAppForm({
    schema: createOAuthClientAppSchema,
    defaultValues: defaults,
    onSubmit: async ({ value }) => {
      await mutation.mutateAsync(value)
    },
  })

  useEffect(() => {
    if (open) {
      form.reset(defaults)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reset only on open transition
  }, [open])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-[525px]">
        <DialogHeader>
          <DialogTitle>{m['credit_buckets.coverage_create_title']()}</DialogTitle>
          <DialogDescription>{m['credit_buckets.coverage_create_description']()}</DialogDescription>
        </DialogHeader>

        <AppForm>
          <form
            onSubmit={(e) => {
              e.preventDefault()
              e.stopPropagation()
              form.handleSubmit()
            }}
            className="space-y-4"
          >
            <form.Field name="clientId">
              {/* eslint-disable-next-line @typescript-eslint/no-explicit-any */}
              {(field: any) => (
                <div className="space-y-2">
                  <Label htmlFor="bucket-create-client-id">
                    {m['client_apps.form_client_id_label']()}
                  </Label>
                  <Input
                    id="bucket-create-client-id"
                    placeholder={m['client_apps.form_client_id_placeholder']()}
                    value={field.state.value}
                    onChange={(e) => field.handleChange(e.target.value)}
                    data-testid="bucket-create-client-app-client-id"
                  />
                  {(field.state.meta.isTouched || form.state.isSubmitted) &&
                    field.state.meta.errors.length > 0 && (
                      <p className="text-sm text-destructive" role="alert">
                        {getFieldErrorMessage(field.state.meta)}
                      </p>
                    )}
                </div>
              )}
            </form.Field>

            <form.Field name="name">
              {/* eslint-disable-next-line @typescript-eslint/no-explicit-any */}
              {(field: any) => (
                <div className="space-y-2">
                  <Label htmlFor="bucket-create-client-name">
                    {m['client_apps.form_name_label']()}
                  </Label>
                  <Input
                    id="bucket-create-client-name"
                    value={field.state.value}
                    onChange={(e) => field.handleChange(e.target.value)}
                    data-testid="bucket-create-client-app-name"
                  />
                  {(field.state.meta.isTouched || form.state.isSubmitted) &&
                    field.state.meta.errors.length > 0 && (
                      <p className="text-sm text-destructive" role="alert">
                        {getFieldErrorMessage(field.state.meta)}
                      </p>
                    )}
                </div>
              )}
            </form.Field>

            <form.Field name="redirectUris">
              {/* eslint-disable-next-line @typescript-eslint/no-explicit-any */}
              {(field: any) => (
                <div className="space-y-2">
                  <RedirectUrisInput
                    value={toUriItems(field.state.value)}
                    onChange={(items) => field.handleChange(items.map((item) => item.value))}
                    label={m['client_apps.form_redirect_uris_label']()}
                    helpText={m['client_apps.form_redirect_uris_help']()}
                    required
                    dataTestId="bucket-create-client-app-redirect-uris"
                  />
                  {form.state.isSubmitted && field.state.meta.errors.length > 0 && (
                    <p className="text-sm text-destructive" role="alert">
                      {getFieldErrorMessage(field.state.meta)}
                    </p>
                  )}
                </div>
              )}
            </form.Field>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => onOpenChange(false)}
                disabled={mutation.isPending}
              >
                {m['common.cancel']()}
              </Button>
              <Button
                type="submit"
                disabled={mutation.isPending}
                data-testid="bucket-create-client-app-submit"
              >
                {mutation.isPending
                  ? m['client_apps.form_saving']()
                  : m['credit_buckets.coverage_create_button']()}
              </Button>
            </DialogFooter>
          </form>
        </AppForm>
      </DialogContent>

      {createdSecret && (
        <ClientSecretResultDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setCreatedSecret(null)
              onOpenChange(false)
            }
          }}
          clientSecret={createdSecret}
          dataTestId="bucket-client-app-secret-dialog"
          secretTestId="bucket-client-app-secret-value"
          copyTestId="bucket-client-app-secret-copy"
        />
      )}
    </Dialog>
  )
}
