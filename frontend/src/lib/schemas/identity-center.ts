import { z } from 'zod'
export const httpsUrl = z
  .string()
  .url()
  .refine((value) => {
    try {
      const url = new URL(value)
      return url.protocol === 'https:' && !value.includes('#') && !url.password && !url.username
    } catch {
      return false
    }
  })
export const certsSchema = z
  .array(z.string().regex(/^-----BEGIN CERTIFICATE-----[\s\S]+-----END CERTIFICATE-----$/))
  .min(1)
  .max(8)
export const groupNameSchema = z.string().trim().min(1).max(100)
export const appLoginUrl = z
  .string()
  .max(2048)
  .url()
  .refine((value) => {
    try {
      const url = new URL(value)
      return (
        /^https?:\/\/[^/\\\s]/i.test(value) &&
        !value.includes('\\') &&
        !/\p{Cc}/u.test(value) &&
        !url.username &&
        !url.password
      )
    } catch {
      return false
    }
  })
