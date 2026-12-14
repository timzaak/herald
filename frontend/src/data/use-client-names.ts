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

/**
 * Raw client app items for `realmId`, empty while loading or on failure
 * (same failure semantics and query options as useClientNames, so both
 * resolve to one cache entry). Consumers degrade on failure — e.g. hide
 * a picker and fall back — instead of erroring.
 */
export function useClientApps(realmId: string, enabled = true) {
  const { data } = useQuery({
    ...clientAppsQueryOptions(realmId, { page: 0, pageSize: 100 }),
    enabled: enabled && !!realmId,
  })
  return data?.items ?? []
}
