import { useState } from 'react'
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import {
  confirmScimConflictLink,
  cancelScimConflictLink,
  type ScimProvisioningLinkDto,
} from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { useEicAction } from '@/components/identity-center/use-eic'
import { m } from '@/paraglide/messages'

export function ScimConflictReviewDialog({
  link,
  close,
}: {
  link: ScimProvisioningLinkDto
  close: () => void
}) {
  const action = useEicAction()
  const [blocked, block] = useState(false)
  const remote = link.conflictSummary
  if (!remote) return null
  const path = { clientAppId: link.clientAppId, linkId: link.linkId }
  const locked = remote.alreadyLinkedToAnotherUser || blocked
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !action.pending) close()
      }}
    >
      <DialogContent className="max-h-[85vh] overflow-y-auto break-all [&_[data-slot=dialog-close]]:size-11 [&_[data-slot=dialog-close]]:top-1 [&_[data-slot=dialog-close]]:right-1 [&_button]:min-h-11">
        <DialogTitle>{m['eic.review']()}</DialogTitle>
        <p>App ID · {link.clientAppId}</p>
        {locked && <p role="alert">{m['eic.linked']()}</p>}
        <div className="grid gap-4 sm:grid-cols-2">
          <section>
            <strong>Herald</strong>
            <p>{link.heraldEmail}</p>
            <p>{link.heraldNickname}</p>
            <p>{link.heraldUserStatus}</p>
            <p>externalId · {link.externalId}</p>
          </section>
          <section>
            <strong>SCIM · {remote.remoteId}</strong>
            <p>{remote.remoteEmail}</p>
            <p>{[remote.remoteDisplayName, remote.remoteUserName].filter(Boolean).join(' · ')}</p>
            <p className={remote.remoteExternalId !== link.externalId ? 'font-semibold' : ''}>
              externalId · {remote.remoteExternalId || '—'}
            </p>
            <p>active · {remote.remoteActive == null ? '—' : String(remote.remoteActive)}</p>
            {remote.detectedAt}
          </section>
        </div>
        <Button
          disabled={locked || action.pending}
          onClick={() =>
            action.ask({
              title: m['eic.link'](),
              details: (
                <>
                  App ID · {link.clientAppId} · {link.heraldEmail} → {remote.remoteId}.{' '}
                  {m['eic.linkRisk']()}
                </>
              ),
              run: () =>
                confirmScimConflictLink({
                  path,
                  body: { confirmed: true, expectedRemoteId: remote.remoteId },
                }),
              done: close,
              failed: (e) => {
                if (resolveApiError(e).code === 'EIC_SCIM_REMOTE_ALREADY_LINKED') block(true)
              },
            })
          }
        >
          {m['eic.link']()}
        </Button>
        <Button
          variant="outline"
          disabled={action.pending}
          onClick={() =>
            action.ask({
              title: m['eic.skip'](),
              details: (
                <>
                  App ID · {link.clientAppId} · {link.heraldEmail} · {m['eic.paused']()}
                </>
              ),
              run: () => cancelScimConflictLink({ path }),
              done: close,
            })
          }
        >
          {m['eic.skip']()}
        </Button>
        {action.dialog}
      </DialogContent>
    </Dialog>
  )
}
