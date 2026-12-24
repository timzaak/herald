import { z } from 'zod'
import { m } from '@/paraglide/messages'

/** datetime-local value → RFC 3339; `undefined` for empty so the field is omitted. */
function normalizeExpiresAt(value: string): string | undefined {
  if (!value) return undefined
  // datetime-local gives "YYYY-MM-DDTHH:mm" — append seconds and UTC zone
  return new Date(value).toISOString()
}

export const createApiKeySchema = z.object({
  name: z
    .string()
    .min(1, { error: () => m['api_keys.name_required']() })
    .max(100, { error: () => m['api_keys.name_max_length']() }),
  // Required: every key is explicitly bound to a client app — the bound app
  // is the auth gate (a disabled app kills the key), so a default binding
  // would hide which gate applies.
  clientAppId: z.string().uuid({ error: () => m['api_keys.client_app_required']() }),
  expiresAt: z
    .string()
    .optional()
    .transform((val) => (val === undefined || val === '' ? undefined : normalizeExpiresAt(val))),
})

export const updateApiKeySchema = z.object({
  name: z
    .string()
    .min(1, { error: () => m['api_keys.name_required']() })
    .max(100, { error: () => m['api_keys.name_max_length']() }),
  enabled: z.boolean(),
  expiresAt: z
    .string()
    .nullable()
    .transform((val) => (val === null || val === '' ? null : val ? normalizeExpiresAt(val) : null)),
})

export type CreateApiKeyFormData = z.infer<typeof createApiKeySchema>
export type UpdateApiKeyFormData = z.infer<typeof updateApiKeySchema>
