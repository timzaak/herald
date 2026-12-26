import { toast } from 'sonner'
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { useCopyToClipboard } from '@/hooks/use-copy-to-clipboard'
import { m } from '@/paraglide/messages'

interface ClientSecretResultDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  clientSecret: string
  dataTestId?: string
  secretTestId?: string
  copyTestId?: string
}

/**
 * One-time client secret display (same modal + copy pattern as the reset
 * password result dialog): a self-dismissing toast risks losing the secret
 * before it is saved, so the secret stays until the user acknowledges it.
 */
export function ClientSecretResultDialog({
  open,
  onOpenChange,
  clientSecret,
  dataTestId,
  secretTestId,
  copyTestId,
}: ClientSecretResultDialogProps) {
  const { copied, copyToClipboard } = useCopyToClipboard()

  async function handleCopy() {
    try {
      await copyToClipboard(clientSecret)
    } catch {
      toast.error(m['client_apps.secret_copy_failed']())
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent data-testid={dataTestId}>
        <DialogHeader>
          <DialogTitle>{m['client_apps.created_secret_title']()}</DialogTitle>
        </DialogHeader>
        <div className="space-y-4">
          <div className="rounded-md border bg-muted p-3">
            <code className="block break-all text-sm font-mono" data-testid={secretTestId}>
              {clientSecret}
            </code>
          </div>
          <Button variant="outline" size="sm" onClick={handleCopy} data-testid={copyTestId}>
            {copied ? m['common.copied']() : m['common.copy']()}
          </Button>
          <p className="text-sm text-muted-foreground">{m['client_apps.created_with_secret']()}</p>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            {m['common.close']()}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
