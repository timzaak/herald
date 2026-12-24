import type { ReactNode } from 'react'
import { Info } from 'lucide-react'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'

interface InfoTooltipProps {
  /** Full hint text; doubles as the trigger's aria-label so the tooltip content is reachable without hover. */
  label: string
  testId?: string
  contentTestId?: string
  contentClassName?: string
  iconClassName?: string
  children: ReactNode
}

// Icon button (not a bare span): keyboard focus + aria-label keep the hint reachable without hover.
export function InfoTooltip({
  label,
  testId,
  contentTestId,
  contentClassName,
  iconClassName = 'h-4 w-4',
  children,
}: InfoTooltipProps) {
  return (
    <TooltipProvider delayDuration={200}>
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            type="button"
            aria-label={label}
            data-testid={testId}
            className="text-muted-foreground hover:text-foreground"
          >
            <Info className={iconClassName} aria-hidden />
          </button>
        </TooltipTrigger>
        <TooltipContent data-testid={contentTestId} className={contentClassName}>
          {children}
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  )
}
