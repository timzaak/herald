import { useMutation, useQueryClient, type QueryKey } from '@tanstack/react-query'
import { toast } from 'sonner'
import { getErrorMessage } from '@/lib/error-utils'

interface UseFormMutationOptions<TData, TVariables> {
  mutationFn: (variables: TVariables) => Promise<TData>
  getSuccessMessage?: (data: TData) => string
  invalidateQueries?: QueryKey[]
  onSuccess?: (data: TData) => void
  /** When provided, replaces the default error toast (caller owns the notification). */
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
      toast.success(getSuccessMessage?.(data) ?? 'Success')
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
