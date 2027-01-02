import { useEffect, useRef, useState } from 'react'
import type { SamlIdpTransactionProbeResponse, SamlPostFormPayload } from '@/lib/api-generated'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

export function SamlDisclosureConfirmCard({
  probe,
  pending,
  decide,
}: {
  probe: SamlIdpTransactionProbeResponse
  pending: boolean
  decide: (approved: boolean) => void
}) {
  return (
    <div className="space-y-5 break-words">
      {probe.clientAppIconUrl && <img src={probe.clientAppIconUrl} alt="" className="size-10" />}
      <h1 className="text-xl font-semibold">
        {m['eic.share']()} {probe.clientAppName}
      </h1>
      <p>{probe.spEntityId}</p>
      <dl className="divide-y">
        {probe.disclosureAttributes.map((a) => (
          <div key={a.attributeKey} className="py-3">
            <dt className="font-semibold">
              {a.attributeKey === 'persistent_name_id' ? m['eic.stable']() : a.samlName}{' '}
              {a.newlyRequested && <span>{m['eic.new']()}</span>}
            </dt>
            <dd>
              {a.willSend
                ? a.previewValue
                : a.omittedReason === 'EMAIL_NOT_VERIFIED'
                  ? m['eic.omitted']()
                  : m['eic.unset']()}
            </dd>
          </div>
        ))}
      </dl>
      <div className="flex flex-wrap gap-3">
        <Button className="min-h-11" disabled={pending} onClick={() => decide(true)}>
          {m['eic.allow']()}
        </Button>
        <Button
          className="min-h-11"
          variant="outline"
          disabled={pending}
          onClick={() => decide(false)}
        >
          {m['eic.deny']()}
        </Button>
      </div>
    </div>
  )
}
export function SamlAutoPostForm({ payload }: { payload: SamlPostFormPayload }) {
  const form = useRef<HTMLFormElement>(null)
  const sent = useRef(false)
  const [slow, setSlow] = useState(false)
  useEffect(() => {
    if (!sent.current && form.current) {
      sent.current = true
      form.current.submit()
    }
    const timer = setTimeout(() => setSlow(true), 1000)
    return () => clearTimeout(timer)
  }, [])
  return (
    <form method="post" action={payload.acsUrl} ref={form}>
      <input type="hidden" name="SAMLResponse" value={payload.samlResponse} />
      {payload.relayState != null && (
        <input type="hidden" name="RelayState" value={payload.relayState} />
      )}
      <p role="status">{m['eic.redirecting']()}</p>
      {slow && (
        <Button type="submit" className="min-h-11">
          {m['eic.launch']()}
        </Button>
      )}
    </form>
  )
}
