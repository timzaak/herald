import { useQuery } from '@tanstack/react-query'
import { PageHeader } from '@/components/shared'
import { Button } from '@/components/ui/button'
import { userPortalAppsQueryOptions } from '@/data/query-options'
import { useResolvedRealmId } from '@/lib/realm-routing'
import { appLoginUrl } from '@/lib/schemas/identity-center'
import { m } from '@/paraglide/messages'

export function UserPortalAppsPage() {
  const query = useQuery(userPortalAppsQueryOptions(useResolvedRealmId()))
  return (
    <div className="space-y-6">
      <PageHeader title={m['eic.apps']()} />
      <Button
        variant="outline"
        className="min-h-11"
        disabled={query.isFetching}
        onClick={() => query.refetch()}
      >
        {query.isError ? m['common.retry']() : m['eic.refresh']()}
      </Button>
      {query.isFetching && <p role="status">{m['eic.loading']()}</p>}
      {query.isError ? (
        <p role="alert">{m['eic.loadError']()}</p>
      ) : query.data?.apps.length === 0 ? (
        <p>{m['eic.noApps']()}</p>
      ) : (
        <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
          {query.data?.apps.map((app) => (
            <article key={app.id} className="rounded-lg border p-5 space-y-3 break-words min-w-0">
              {app.iconUrl && <img alt="" src={app.iconUrl} className="size-10" />}
              <h2 className="font-semibold">{app.name}</h2>
              <p className="text-sm text-muted-foreground">{app.description}</p>
              {app.requireMfa && !query.data.sessionMfaVerified && <p>{m['eic.step']()}</p>}
              {app.accessStatus === 'ready' &&
              app.loginUrl &&
              appLoginUrl.safeParse(app.loginUrl).success ? (
                <a
                  className="inline-flex items-center min-h-11 underline"
                  href={app.loginUrl}
                  rel="noopener noreferrer"
                >
                  {m['eic.launch']()}
                </a>
              ) : app.accessStatus === 'ready' ? (
                <p>{m['eic.noUrl']()}</p>
              ) : (
                <p>
                  {app.accessStatus === 'provisioning' ? m['eic.pending']() : m['eic.blocked']()}
                </p>
              )}
            </article>
          ))}
        </div>
      )}
    </div>
  )
}
