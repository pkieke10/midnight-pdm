import * as React from 'react'
import { createPortal } from 'react-dom'
import { cn } from '../../lib/utils'

interface DropdownContextValue {
  open: boolean
  setOpen: (v: boolean) => void
  rootRef: React.RefObject<HTMLDivElement>
  menuRef: React.RefObject<HTMLDivElement>
}
const DropdownContext = React.createContext<DropdownContextValue | null>(null)

export function DropdownMenu({ children }: { children: React.ReactNode }) {
  const [open, setOpen] = React.useState(false)
  const rootRef = React.useRef<HTMLDivElement>(null)
  const menuRef = React.useRef<HTMLDivElement>(null)

  React.useEffect(() => {
    if (!open) return
    const onDown = (e: MouseEvent) => {
      const t = e.target as Node
      if (rootRef.current?.contains(t) || menuRef.current?.contains(t)) return
      setOpen(false)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false)
    }
    document.addEventListener('mousedown', onDown)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('mousedown', onDown)
      document.removeEventListener('keydown', onKey)
    }
  }, [open])

  return (
    <DropdownContext.Provider value={{ open, setOpen, rootRef, menuRef }}>
      <div ref={rootRef} className="relative inline-block">
        {children}
      </div>
    </DropdownContext.Provider>
  )
}

export function DropdownMenuTrigger({ children, asChild }: { children: React.ReactNode; asChild?: boolean }) {
  const ctx = React.useContext(DropdownContext)
  if (!ctx) throw new Error('DropdownMenuTrigger outside DropdownMenu')
  if (asChild && React.isValidElement(children)) {
    const child = children as React.ReactElement<{
      onClick?: (e: React.MouseEvent) => void
      'aria-expanded'?: boolean
      'aria-haspopup'?: boolean
    }>
    return React.cloneElement(child, {
      'aria-expanded': ctx.open,
      'aria-haspopup': true,
      onClick: (e: React.MouseEvent) => {
        child.props.onClick?.(e)
        ctx.setOpen(!ctx.open)
      },
    })
  }
  return (
    <span
      role="button"
      tabIndex={0}
      aria-haspopup
      aria-expanded={ctx.open}
      onClick={() => ctx.setOpen(!ctx.open)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault()
          ctx.setOpen(!ctx.open)
        }
      }}
    >
      {children}
    </span>
  )
}

export function DropdownMenuContent({ className, children }: { className?: string; children: React.ReactNode }) {
  const ctx = React.useContext(DropdownContext)
  const open = !!ctx?.open
  const rootRef = ctx?.rootRef
  const menuRef = ctx?.menuRef

  const [pos, setPos] = React.useState<{ top: number; left: number } | null>(null)

  React.useLayoutEffect(() => {
    if (!open || !rootRef?.current) {
      setPos(null)
      return
    }
    const update = () => {
      const anchor = rootRef.current
      if (!anchor) return
      const rect = anchor.getBoundingClientRect()
      const menu = menuRef?.current
      const width = menu?.offsetWidth || 176
      const height = menu?.offsetHeight || 164
      let top = rect.bottom + 6
      if (top + height > window.innerHeight - 8) {
        top = Math.max(8, rect.top - height - 6)
      }
      const left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8))
      setPos({ top, left })
    }
    update()
    window.addEventListener('resize', update)
    window.addEventListener('scroll', update, true)
    return () => {
      window.removeEventListener('resize', update)
      window.removeEventListener('scroll', update, true)
    }
  }, [open, rootRef, menuRef])

  React.useEffect(() => {
    if (!open) return
    const menu = menuRef?.current
    const first = menu?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')
    first?.focus()
  }, [open, menuRef])

  if (!ctx || !ctx.open) return null

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      style={pos ? { top: pos.top, left: pos.left } : { top: 0, left: 0, visibility: 'hidden' }}
      className={cn(
        'fixed z-50 min-w-[11rem] overflow-hidden rounded-lg border border-input bg-popover p-1 text-popover-foreground shadow-overlay',
        className
      )}
    >
      {children}
    </div>,
    document.body
  )
}

export function DropdownMenuItem({
  className,
  children,
  onClick,
  disabled,
}: {
  className?: string
  children: React.ReactNode
  onClick?: () => void
  disabled?: boolean
}) {
  const ctx = React.useContext(DropdownContext)
  return (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      className={cn(
        'relative flex w-full cursor-default select-none items-center gap-2 rounded-md px-2.5 py-2 text-left text-sm outline-none transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:text-accent-foreground disabled:pointer-events-none disabled:opacity-50',
        className
      )}
      onClick={() => {
        ctx?.setOpen(false)
        onClick?.()
      }}
    >
      {children}
    </button>
  )
}

export function DropdownMenuSeparator({ className }: { className?: string }) {
  return <div className={cn('-mx-1 my-1 h-px bg-border', className)} />
}
