import { useState, useMemo } from 'react'
import { format } from 'date-fns'
import { Clock, ChevronDown, ChevronUp, ArrowUp } from 'lucide-react'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { Button } from '@/components/ui/button'
import { HistoryEventBadge } from './history-event-badge'
import type { SubscriptionHistoryEvent } from '@/types/billing'
import { m } from '@/paraglide/messages'
import { formatDate } from '@/lib/date-utils'

interface UserSubscriptionTimelineProps {
  events: SubscriptionHistoryEvent[]
  loading?: boolean
}

interface EventCardProps {
  event: SubscriptionHistoryEvent
  isExpanded: boolean
  onToggle: () => void
}

function StateDetail({ label, value }: { label: string; value: string | undefined }) {
  if (!value) return null
  return (
    <div>
      <span className="text-muted-foreground">{label}: </span>
      {value}
    </div>
  )
}

function EventCard({ event, isExpanded, onToggle }: EventCardProps) {
  const timestamp = format(new Date(event.timestamp), 'PPp')

  const hasDetails = event.previousState || event.newState

  return (
    <div
      className="border-l-2 border-muted pl-6 pb-8 last:pb-0 relative"
      data-testid={`timeline-event-${event.id}`}
    >
      <div className="absolute -left-[5px] top-6 w-2.5 h-2.5 rounded-full bg-primary" />

      <div className="space-y-3">
        <div className="flex items-center justify-between flex-wrap gap-2">
          <div className="flex items-center gap-2">
            <HistoryEventBadge eventType={event.eventType} />
            <span className="text-sm text-muted-foreground">{timestamp}</span>
          </div>
          {hasDetails && (
            <Button
              variant="ghost"
              size="sm"
              onClick={onToggle}
              className="h-7 px-2 text-xs"
              data-testid={`toggle-event-details-${event.id}`}
            >
              {isExpanded ? (
                <>
                  <ChevronUp className="h-3 w-3 mr-1" />
                  {m['billing.subscription_hide_details']()}
                </>
              ) : (
                <>
                  <ChevronDown className="h-3 w-3 mr-1" />
                  {m['billing.subscription_show_details']()}
                </>
              )}
            </Button>
          )}
        </div>

        <div className="space-y-1">
          {event.actor && (
            <p className="text-sm">
              <span className="text-muted-foreground">{m['billing.subscription_actor']()}: </span>
              {event.actor}
            </p>
          )}

          {event.changes && event.changes.changedFields && (
            <div className="text-sm">
              <span className="text-muted-foreground">{m['billing.subscription_changed']()}: </span>
              <span className="font-medium">{event.changes.changedFields.join(', ')}</span>
            </div>
          )}

          {isExpanded && hasDetails && (
            <div className="mt-3 space-y-3 p-3 bg-muted/30 rounded-lg">
              {event.previousState && (
                <div className="space-y-2">
                  <p className="text-xs font-semibold text-muted-foreground uppercase tracking-wide">
                    {m['billing.subscription_previous_state']()}
                  </p>
                  <div className="space-y-1 text-sm">
                    <StateDetail
                      label={m['billing.subscription_state_detail_status']()}
                      value={event.previousState.status}
                    />
                    <StateDetail
                      label={m['billing.subscription_entitlement_key_label']()}
                      value={event.previousState.entitlementKey}
                    />
                    <StateDetail
                      label={m['billing.subscription_payment_provider_label']()}
                      value={event.previousState.paymentProvider}
                    />
                    {event.previousState.currentPeriodStart &&
                      event.previousState.currentPeriodEnd && (
                        <div>
                          <span className="text-muted-foreground">
                            {m['billing.subscription_state_detail_period']()}:{' '}
                          </span>
                          {formatDate(event.previousState.currentPeriodStart)} -{' '}
                          {formatDate(event.previousState.currentPeriodEnd)}
                        </div>
                      )}
                  </div>
                </div>
              )}

              {event.newState && (
                <div className="space-y-2">
                  <p className="text-xs font-semibold text-muted-foreground uppercase tracking-wide">
                    {m['billing.subscription_new_state']()}
                  </p>
                  <div className="space-y-1 text-sm">
                    <StateDetail
                      label={m['billing.subscription_state_detail_status']()}
                      value={event.newState.status}
                    />
                    <StateDetail
                      label={m['billing.subscription_entitlement_key_label']()}
                      value={event.newState.entitlementKey}
                    />
                    <StateDetail
                      label={m['billing.subscription_payment_provider_label']()}
                      value={event.newState.paymentProvider}
                    />
                    {event.newState.currentPeriodStart && event.newState.currentPeriodEnd && (
                      <div>
                        <span className="text-muted-foreground">
                          {m['billing.subscription_state_detail_period']()}:{' '}
                        </span>
                        {formatDate(event.newState.currentPeriodStart)} -{' '}
                        {formatDate(event.newState.currentPeriodEnd)}
                      </div>
                    )}
                  </div>
                </div>
              )}

              {event.changes &&
                (event.changes.previousEntitlementKey || event.changes.newEntitlementKey) && (
                  <div className="flex items-center gap-2 text-sm pt-2 border-t border-border/50">
                    {event.changes.previousEntitlementKey && event.changes.newEntitlementKey ? (
                      <>
                        <ArrowUp className="h-4 w-4 text-primary" />
                        <span className="text-muted-foreground">
                          {m['billing.subscription_plan_changed']()}
                        </span>
                      </>
                    ) : event.changes.newEntitlementKey ? (
                      <>
                        <ArrowUp className="h-4 w-4 text-primary" />
                        <span className="text-muted-foreground">
                          {m['billing.subscription_plan_assigned']()}
                        </span>
                      </>
                    ) : null}
                  </div>
                )}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

export function UserSubscriptionTimeline({
  events,
  loading = false,
}: UserSubscriptionTimelineProps) {
  const [expandedEvents, setExpandedEvents] = useState<Set<string>>(new Set())

  const toggleEvent = (eventId: string) => {
    setExpandedEvents((prev) => {
      const next = new Set(prev)
      if (next.has(eventId)) {
        next.delete(eventId)
      } else {
        next.add(eventId)
      }
      return next
    })
  }

  const sortedEvents = useMemo(
    () =>
      [...events].sort((a, b) => new Date(b.timestamp).getTime() - new Date(a.timestamp).getTime()),
    [events]
  )

  if (loading) {
    return (
      <Card data-testid="subscription-timeline-loading">
        <CardContent className="py-8">
          <div className="flex items-center justify-center text-muted-foreground">
            <Clock className="h-5 w-5 mr-2 animate-spin" />
            {m['billing.subscription_timeline_loading']()}
          </div>
        </CardContent>
      </Card>
    )
  }

  if (events.length === 0) {
    return (
      <Card data-testid="subscription-timeline-empty">
        <CardContent className="py-8">
          <div className="text-center text-muted-foreground">
            {m['billing.subscription_no_history_available']()}
          </div>
        </CardContent>
      </Card>
    )
  }

  return (
    <Card data-testid="subscription-timeline">
      <CardHeader>
        <CardTitle className="text-xl">{m['billing.subscription_history_title']()}</CardTitle>
      </CardHeader>
      <CardContent>
        <div className="space-y-0">
          {sortedEvents.map((event) => (
            <EventCard
              key={event.id}
              event={event}
              isExpanded={expandedEvents.has(event.id)}
              onToggle={() => toggleEvent(event.id)}
            />
          ))}
        </div>
      </CardContent>
    </Card>
  )
}
