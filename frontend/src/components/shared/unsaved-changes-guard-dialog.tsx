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
import { m } from '@/paraglide/messages'

/** Structural subset of TanStack Router's blocker resolver with `withResolver: true`. */
interface UnsavedChangesBlocker {
  status: 'blocked' | 'idle'
  proceed?: () => void
  reset?: () => void
}

export function UnsavedChangesGuardDialog({
  blocker,
  contentClassName,
}: {
  blocker: UnsavedChangesBlocker
  contentClassName?: string
}) {
  const isOpen = blocker.status === 'blocked'
  return (
    <AlertDialog
      open={isOpen}
      onOpenChange={(open) => {
        // Cancel (or ESC / overlay click) closes the native dialog: stay and reset the blocker.
        if (!open) blocker.reset?.()
      }}
    >
      <AlertDialogContent className={contentClassName} data-testid="unsaved-changes-dialog">
        <AlertDialogHeader>
          <AlertDialogTitle>{m['common.unsaved_changes_title']()}</AlertDialogTitle>
          <AlertDialogDescription>
            {m['common.unsaved_changes_description']()}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel data-testid="unsaved-changes-stay-button">
            {m['common.unsaved_changes_stay']()}
          </AlertDialogCancel>
          <AlertDialogAction
            className="bg-destructive text-destructive-foreground hover:bg-destructive/90"
            data-testid="unsaved-changes-leave-button"
            onClick={() => blocker.proceed?.()}
          >
            {m['common.unsaved_changes_leave']()}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
