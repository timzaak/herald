/**
 * UI-language → `account.locale` sync (US-I18N-004): the US-EE-001 signup
 * seed is write-once, so without this a later UI switch never changes email
 * language. Fire-and-forget: a failed sync never blocks the UI switch.
 */
import { updateMyLocale } from '@/lib/api-generated'

/** Mirror the signed-in user's current UI language into `account.locale`. Never throws. */
export async function syncAccountLocale(locale: string): Promise<void> {
  try {
    const { error } = await updateMyLocale({ body: { locale } })
    if (error) {
      console.warn('[locale-sync] failed to sync account locale', error)
    }
  } catch (error) {
    console.warn('[locale-sync] failed to sync account locale', error)
  }
}
