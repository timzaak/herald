import type { QueryClient } from '@tanstack/react-query'
import type { ResolvedApiError } from '@/lib/error-utils'
import { queryKeys } from '@/data/query-options'
import { m } from '@/paraglide/messages'

// Deterministic 403 `phone_disabled_for_client` (the app disabled phone
// mid-flow): invalidate the phone status so every surface hides fail-closed
// and return the rejection copy; `null` lets other failures use their own path.
export function phoneDisabledForClientMessage(
  failure: ResolvedApiError,
  queryClient: QueryClient
): string | null {
  if (!(failure.status === 403 && failure.code === 'phone_disabled_for_client')) return null
  void queryClient.invalidateQueries({ queryKey: queryKeys.userPhoneStatus() })
  return m['profile.phone_error_disabled_for_client']()
}
