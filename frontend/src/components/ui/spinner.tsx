import { cn } from '@/lib/utils'
import { m } from '@/paraglide/messages'

export interface SpinnerProps {
  className?: string
  size?: 'sm' | 'md' | 'lg'
}

const sizeClasses = {
  sm: 'w-3 h-3 border-2',
  md: 'w-4 h-4 border-2',
  lg: 'w-6 h-6 border-[3px]',
}

export function Spinner({ className, size = 'md' }: SpinnerProps) {
  return (
    <div
      className={cn(
        'animate-spin rounded-full border-current border-r-transparent',
        sizeClasses[size],
        className
      )}
      role="status"
      aria-label={m['common.loading']()}
    >
      <span className="sr-only">{m['common.loading']()}</span>
    </div>
  )
}
