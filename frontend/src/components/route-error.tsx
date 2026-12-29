import { useState } from 'react'
import { useRouter, type ErrorComponentProps } from '@tanstack/react-router'
import { TriangleAlert, RefreshCw, Home } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { RealmRequiredError } from '@/lib/realm-routing'
import { m } from '@/paraglide/messages'

export function RootRouteError({ error, reset }: ErrorComponentProps) {
  const router = useRouter()
  const [showDetail, setShowDetail] = useState(false)
  const needsRealm = error instanceof RealmRequiredError
  // ErrorComponentProps.error is `unknown` in current @tanstack/react-router;
  // thrown values may be plain objects carrying `message`, not just Error.
  const detailMessage = (error as { message?: unknown } | undefined)?.message

  const retry = () => {
    // Invalidate re-runs the failed loader; reset clears the catch boundary.
    router.invalidate()
    reset()
  }

  return (
    <div className="flex min-h-screen items-center justify-center bg-background p-4">
      <div className="w-full max-w-md text-center">
        <div className="mx-auto mb-5 flex size-14 items-center justify-center rounded-full bg-destructive/10">
          <TriangleAlert className="size-7 text-destructive" />
        </div>
        <h1 className="mb-2 text-xl font-semibold text-foreground">
          {needsRealm ? m['error.realm_required_title']() : m['error.page_failed_title']()}
        </h1>
        <p className="mb-6 text-sm text-muted-foreground">
          {needsRealm
            ? m['error.realm_required_description']()
            : m['error.page_failed_description']()}
        </p>
        <div className="flex items-center justify-center gap-3">
          {/* No retry for a missing realm prefix: it is decided by the URL alone, retry can never succeed. */}
          {!needsRealm && (
            <Button onClick={retry}>
              <RefreshCw />
              {m['common.retry']()}
            </Button>
          )}
          <Button variant="outline" onClick={() => window.location.assign('/')}>
            <Home />
            {m['error.back_home']()}
          </Button>
        </div>
        {import.meta.env.DEV && detailMessage != null ? (
          <div className="mt-6 text-left">
            <button
              type="button"
              onClick={() => setShowDetail((s) => !s)}
              className="text-xs text-muted-foreground underline-offset-2 hover:underline"
            >
              {showDetail ? m['error.hide_detail']() : m['error.show_detail']()}
            </button>
            {showDetail ? (
              <pre className="mt-2 max-h-48 overflow-auto rounded-md bg-muted p-3 text-xs text-muted-foreground">
                <code>{String(detailMessage)}</code>
              </pre>
            ) : null}
          </div>
        ) : null}
      </div>
    </div>
  )
}
