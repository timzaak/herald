import { getUserStatusLabel, USER_STATUS_COLORS } from '@/lib/constants/user'
import type { UserStatus } from '@/lib/constants/user'

/** Status pill: the user table and detail page render the same status markup,
 *  so badge styling/labels can't drift between the list and detail views. */
export function UserStatusBadge({ status, testId }: { status: UserStatus; testId?: string }) {
  return (
    <span
      className={`inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-medium ${USER_STATUS_COLORS[status]}`}
      data-testid={testId}
    >
      {getUserStatusLabel(status)}
    </span>
  )
}
