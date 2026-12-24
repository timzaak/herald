import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

/**
 * Surfaces once after a sync when every loaded mapping is still a disabled draft
 * (one-shot gated by the page; never on plain page visits).
 */
interface SyncNextStepDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
}

export function SyncNextStepDialog({ open, onOpenChange }: SyncNextStepDialogProps) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md" data-testid="sync-next-step-dialog">
        <DialogHeader>
          <DialogTitle>{m['billing.sync_next_step_title']()}</DialogTitle>
          <DialogDescription>{m['billing.sync_next_step_body']()}</DialogDescription>
        </DialogHeader>
        <DialogFooter showCloseButton>
          <Button onClick={() => onOpenChange(false)} data-testid="sync-next-step-dismiss">
            {m['billing.sync_next_step_dismiss']()}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
