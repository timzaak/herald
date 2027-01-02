/**
 * Google One Tap in direct-session mode (no `downstreamState`): the backend
 * returns a flattened BrowserTokenSet and the route owns token storage.
 * `clientId` is the Herald product Client App, NOT the Google GIS `client_id`.
 * The generated OpenAPI type only models the code branch, hence the runtime cast.
 */
import { useMutation } from '@tanstack/react-query'
import { googleOneTap } from '@/lib/api-generated'
import type { OneTapDirectResponse } from '@/lib/api-generated'
export interface UseOneTapLoginMutationOptions {
  realmId: string
  clientId: string
  onSuccess?: (tokenResponse: OneTapDirectResponse) => void
  onError?: (error: unknown) => void
}

export function useOneTapLoginMutation({
  realmId,
  clientId,
  onSuccess,
  onError,
}: UseOneTapLoginMutationOptions) {
  return useMutation({
    mutationFn: async (payload: {
      credential: string
      nonce: string
    }): Promise<OneTapDirectResponse> => {
      const response = await googleOneTap({
        path: { realmId },
        body: {
          credential: payload.credential,
          nonce: payload.nonce,
          clientId,
        },
      })
      if (response.error) throw response.error
      return response.data as unknown as OneTapDirectResponse
    },
    onSuccess: (tokenResponse) => {
      onSuccess?.(tokenResponse)
    },
    onError: (error) => {
      onError?.(error)
    },
  })
}
