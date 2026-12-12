import { useQuery } from '@tanstack/react-query'
import { useMemo } from 'react'
import { clientAppsQueryOptions } from '@/data/query-options'

/**
 * clientId → client display name map for `realmId`.
 *
 * A failure (e.g. no clients.view permission) degrades to an empty map —
 * consumers fall back to raw clientId badges/headings, not an error.
 * `enabled` lets callers defer the fetch until they are actually shown
 * (e.g. only while a dialog is open).
 */
export function useClientNames(realmId: string, enabled = true) {
  const { data: clientAppsData } = useQuery({
    ...clientAppsQueryOptions(realmId, { page: 0, pageSize: 100 }),
    enabled: enabled && !!realmId,
  })
  const clientNames = useMemo(
    () => Object.fromEntries((clientAppsData?.items ?? []).map((app) => [app.clientId, app.name])),
    [clientAppsData]
  )
  return clientNames
}
