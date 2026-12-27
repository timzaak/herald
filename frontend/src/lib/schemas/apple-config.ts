import { z } from 'zod'
import { m } from '@/paraglide/messages'

// Apple policy (upstream library 6.0+): the numeric Apple App ID is required
// when environment is 'production'; sandbox never consults it.
export const appleConfigSchema = z
  .object({
    bundleId: z.string(),
    issuerId: z.string(),
    keyId: z.string(),
    // Sensitive: allow empty string so edits can leave it blank to keep existing.
    privateKeyP8: z.string().or(z.literal('')),
    environment: z.enum(['sandbox', 'production']).default('production'),
    appAppleId: z.string().default(''),
  })
  .superRefine((config, ctx) => {
    if (config.environment !== 'production') return
    const trimmed = config.appAppleId.trim()
    if (trimmed === '' || !/^\d+$/.test(trimmed)) {
      ctx.addIssue({
        code: z.ZodIssueCode.custom,
        path: ['appAppleId'],
        message:
          trimmed === ''
            ? m['billing.apple_app_id_required']()
            : m['billing.apple_app_id_format'](),
      })
    }
  })

export type AppleIapConfigForm = z.infer<typeof appleConfigSchema>

export function getAppleIapConfigDefaults(
  initialValues?: Partial<AppleIapConfigForm>
): AppleIapConfigForm {
  return {
    bundleId: initialValues?.bundleId ?? '',
    issuerId: initialValues?.issuerId ?? '',
    keyId: initialValues?.keyId ?? '',
    privateKeyP8: initialValues?.privateKeyP8 ?? '',
    environment: initialValues?.environment ?? 'production',
    appAppleId: initialValues?.appAppleId ?? '',
  }
}
