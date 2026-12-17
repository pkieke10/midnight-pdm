import * as React from 'react'
import { cn } from '../../lib/utils'

/** Simple styled scroll container (overflow-auto). */
const ScrollArea = React.forwardRef<HTMLDivElement, React.HTMLAttributes<HTMLDivElement>>(
  ({ className, ...props }, ref) => (
    <div ref={ref} className={cn('relative overflow-auto', className)} {...props} />
  )
)
ScrollArea.displayName = 'ScrollArea'

export { ScrollArea }
