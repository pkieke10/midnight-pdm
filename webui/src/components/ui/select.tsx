import * as React from 'react'
import { cn } from '../../lib/utils'

/**
 * Minimal styled wrapper around a native <select>.
 * Usage: <Select value={v} onValueChange={setV}><option value="a">A</option></Select>
 */
export const Select = React.forwardRef<
  HTMLSelectElement,
  React.SelectHTMLAttributes<HTMLSelectElement> & { onValueChange?: (value: string) => void }
>(({ className, children, onValueChange, onChange, ...props }, ref) => {
  return (
    <select
      ref={ref}
      className={cn(
        'select-chevron flex h-9 w-full appearance-none rounded-md border border-border bg-surface/80 px-3 py-1 pr-8 text-sm text-foreground shadow-inner shadow-black/10 transition-colors hover:border-input focus-visible:border-brand/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
        className
      )}
      onChange={(e) => {
        onChange?.(e)
        onValueChange?.(e.target.value)
      }}
      {...props}
    >
      {children}
    </select>
  )
})
Select.displayName = 'Select'
