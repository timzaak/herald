import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { m } from '@/paraglide/messages'

/** Shape of the 409 `bucket_in_use` error body (generated BucketInUseErrorBody). */
export interface BucketInUseError {
  code?: string
  activeSubscriptions?: number
  holdersWithBalance?: number
}

interface DeleteBucketConfirmDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  onConfirm: () => void
  bucketName: string
  /** Set when the delete attempt returned 409 `bucket_in_use`. */
  inUseError?: BucketInUseError | null
  isDeleting?: boolean
}

/**
 * With `inUseError` present the confirm action is hidden and a danger alert
 * shows why deletion was refused (mirrors DeleteConfirmDialog's gating pattern).
 */
export function DeleteBucketConfirmDialog({
  open,
  onOpenChange,
  onConfirm,
  bucketName,
  inUseError,
  isDeleting = false,
}: DeleteBucketConfirmDialogProps) {
  const blocked = !!inUseError

  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent data-testid="delete-bucket-confirm-dialog">
        <AlertDialogHeader>
          <AlertDialogTitle>{m['credit_buckets.delete_title']()}</AlertDialogTitle>
          <AlertDialogDescription asChild>
            <div className="space-y-2">
              {blocked ? (
                <p>{m['credit_buckets.delete_in_use']({ name: bucketName })}</p>
              ) : (
                <>
                  <p>{m['credit_buckets.delete_confirm']({ name: bucketName })}</p>
                  <p className="text-destructive font-medium">
                    {m['credit_buckets.delete_warning']()}
                  </p>
                </>
              )}
            </div>
          </AlertDialogDescription>
        </AlertDialogHeader>

        {blocked && (
          <Alert variant="destructive" data-testid="delete-bucket-error-message">
            <AlertDescription>
              {m['credit_buckets.delete_in_use_detail']({
                activeSubscriptions: inUseError?.activeSubscriptions ?? 0,
                holdersWithBalance: inUseError?.holdersWithBalance ?? 0,
              })}
            </AlertDescription>
          </Alert>
        )}

        <AlertDialogFooter>
          <AlertDialogCancel data-testid="delete-bucket-cancel-button" disabled={isDeleting}>
            {m['common.cancel']()}
          </AlertDialogCancel>
          {!blocked && (
            <AlertDialogAction
              onClick={(e) => {
                e.preventDefault()
                onConfirm()
              }}
              disabled={isDeleting}
              className="bg-destructive text-destructive-foreground hover:bg-destructive/90"
              data-testid="delete-bucket-confirm-button"
            >
              {isDeleting ? m['credit_buckets.deleting']() : m['credit_buckets.delete_button']()}
            </AlertDialogAction>
          )}
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
