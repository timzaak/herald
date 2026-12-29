import { useQuery } from '@tanstack/react-query'
import { listPaymentProviders } from '@/lib/api-generated'
import { listRealmConfigs } from '@/lib/api-generated/sdk.gen'

type RealmConfigList = NonNullable<Awaited<ReturnType<typeof listRealmConfigs>>['data']>

interface PaymentProviderQueriesOptions<TConfig> {
  realmId: string
  platform: string
  configQueryKey: unknown[]
  parseConfig: (configs: RealmConfigList) => TConfig
}

/**
 * Shared query layer for the per-platform payment-provider config routes.
 * Callers must gate prefill on edit mode: the config cache can outlive a
 * deleted provider (staleTime), so a fresh create must start blank.
 */
export function usePaymentProviderQueries<TConfig>({
  realmId,
  platform,
  configQueryKey,
  parseConfig,
}: PaymentProviderQueriesOptions<TConfig>) {
  const {
    data: providers,
    isLoading,
    isError,
    refetch,
  } = useQuery({
    queryKey: ['payment-providers', realmId],
    queryFn: async () => {
      const result = await listPaymentProviders({})
      if (result.error) throw result.error
      return result.data?.providers ?? []
    },
  })

  const provider = providers?.find((p) => p.platform === platform)

  const {
    data: configData,
    isError: isConfigError,
    refetch: refetchConfig,
  } = useQuery({
    queryKey: configQueryKey,
    queryFn: async () => {
      if (!provider) return null
      const result = await listRealmConfigs({})
      if (result.error) throw result.error
      return parseConfig(result.data ?? [])
    },
    enabled: !!provider,
  })

  return {
    provider,
    mode: provider ? ('edit' as const) : ('create' as const),
    isLoading,
    isError,
    configData,
    isConfigError,
    // Either query may have failed independently; refetching both is a no-op
    // for the one that never ran (disabled config query early-returns null).
    retry: () => {
      void refetch()
      void refetchConfig()
    },
  }
}
