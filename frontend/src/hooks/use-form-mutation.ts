import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query'
import { toast } from 'sonner'
import { getErrorMessage } from '@/lib/error-utils'

interface UseFormMutationOptions<TData, TVariables> {
  mutationFn: (variables: TVariables) => Promise<TData>
  /** Localized success message; required so every mutation announces what succeeded. */
  getSuccessMessage: (data: TData) => string
  invalidateQueries?: QueryKey[]
  onSuccess?: (data: TData) => void
  /**
   * When provided, replaces the default error toast (caller owns the notification).
   * Either way errors surface from this hook, so call sites swallow un-awaited
   * handleSubmit rejections instead of leaking unhandled rejections.
   */
  onError?: (error: unknown) => void
}

export function useFormMutation<TData, TVariables>({
  mutationFn,
  getSuccessMessage,
  invalidateQueries = [],
  onSuccess,
  onError,
}: UseFormMutationOptions<TData, TVariables>) {
  const queryClient = useQueryClient()

  const mutation = useMutation({
    mutationFn,
    onSuccess: (data) => {
      invalidateQueries.forEach((key) => queryClient.invalidateQueries({ queryKey: key }))
      // Empty message opts out of the toast (e.g. one-time-secret flows
      // announce success through their own acknowledgement modal).
      const successMessage = getSuccessMessage(data)
      if (successMessage) toast.success(successMessage)
      onSuccess?.(data)
    },
    onError: (error) => {
      if (onError) {
        onError(error)
        return
      }
      toast.error(getErrorMessage(error))
    },
  })

  return {
    isSubmitting: mutation.isPending,
    mutate: mutation.mutateAsync,
  }
}
