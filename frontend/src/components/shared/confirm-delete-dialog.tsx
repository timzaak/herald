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

interface ConfirmDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  title: string
  description: React.ReactNode
  onConfirm: () => void
  confirmLabel?: string
  pendingLabel?: string
  cancelLabel?: string
  isPending?: boolean
  confirmDisabled?: boolean
  confirmClassName?: string
  contentClassName?: string
  contentTestId?: string
  cancelTestId?: string
  confirmTestId?: string
  /**
   * Keep the dialog open through the mutation: the confirm button stops closing
   * it (radix Dialog.Close default) and the caller closes on success via its
   * own onSuccess/onOpenChange. Failure then leaves the dialog retryable.
   */
  preventCloseOnConfirm?: boolean
}

export function ConfirmDialog({
  open,
  onOpenChange,
  title,
  description,
  onConfirm,
  confirmLabel = 'Delete',
  pendingLabel,
  cancelLabel = 'Cancel',
  isPending = false,
  confirmDisabled = false,
  confirmClassName,
  contentClassName,
  contentTestId,
  cancelTestId,
  confirmTestId,
  preventCloseOnConfirm = false,
}: ConfirmDialogProps) {
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent
        className={contentClassName}
        {...(contentTestId && { 'data-testid': contentTestId })}
      >
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel
            disabled={isPending}
            {...(cancelTestId && { 'data-testid': cancelTestId })}
          >
            {cancelLabel}
          </AlertDialogCancel>
          <AlertDialogAction
            onClick={(event) => {
              if (preventCloseOnConfirm) event.preventDefault()
              onConfirm()
            }}
            disabled={confirmDisabled || isPending}
            className={
              confirmClassName ??
              'bg-destructive text-destructive-foreground hover:bg-destructive/90'
            }
            {...(confirmTestId && { 'data-testid': confirmTestId })}
          >
            {isPending ? (pendingLabel ?? `${confirmLabel}...`) : confirmLabel}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
