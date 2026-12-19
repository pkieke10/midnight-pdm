import * as React from 'react'
import { createPortal } from 'react-dom'
import { cn } from '../../lib/utils'
import { Icon } from '../icons'

interface DialogContextValue {
  open: boolean
  onOpenChange: (open: boolean) => void
}
const DialogContext = React.createContext<DialogContextValue | null>(null)

export function Dialog({ open, onOpenChange, children }: DialogContextValue & { children: React.ReactNode }) {
  React.useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onOpenChange(false)
    }
    document.addEventListener('keydown', onKey)
    const previousOverflow = document.body.style.overflow
    document.body.style.overflow = 'hidden'
    return () => {
      document.removeEventListener('keydown', onKey)
      document.body.style.overflow = previousOverflow
    }
  }, [open, onOpenChange])
  return <DialogContext.Provider value={{ open, onOpenChange }}>{children}</DialogContext.Provider>
}

export function DialogTrigger({ children, asChild }: { children: React.ReactNode; asChild?: boolean }) {
  const ctx = React.useContext(DialogContext)
  if (!ctx) throw new Error('DialogTrigger outside Dialog')
  if (asChild && React.isValidElement(children)) {
    return React.cloneElement(children as React.ReactElement<{ onClick?: () => void }>, {
      onClick: () => ctx.onOpenChange(true),
    })
  }
  return <span onClick={() => ctx.onOpenChange(true)}>{children}</span>
}

export function DialogContent({ className, children, labelledBy }: { className?: string; children: React.ReactNode; labelledBy?: string }) {
  const ctx = React.useContext(DialogContext)
  const panel = React.useRef<HTMLDivElement>(null)
  const open = ctx?.open
  React.useEffect(() => {
    if (!open) return
    const previous = document.activeElement
    panel.current?.focus()
    return () => {
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus()
    }
  }, [open])
  if (!ctx || !ctx.open) return null
  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-[#030711]/80 p-4 backdrop-blur-sm"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) ctx.onOpenChange(false)
      }}
    >
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        tabIndex={-1}
        onKeyDown={(event) => {
          if (event.key !== 'Tab') return
          const controls = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(
            'button:not(:disabled), a[href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex="0"]',
          )).filter((el) => el.getClientRects().length > 0)
          const first = controls[0]
          const last = controls[controls.length - 1]
          const active = document.activeElement
          if (!first || active === event.currentTarget || active === (event.shiftKey ? first : last)) {
            event.preventDefault()
            const next = event.shiftKey ? last : first
            next?.focus()
          }
        }}
        className={cn(
          'relative max-h-[88vh] w-full max-w-lg overflow-y-auto rounded-xl border border-input bg-popover text-popover-foreground shadow-overlay outline-none scrollbar-subtle',
          className
        )}
      >
        <button
          type="button"
          aria-label="Close dialog"
          onClick={() => ctx.onOpenChange(false)}
          className="absolute right-3.5 top-3.5 z-10 grid h-8 w-8 place-items-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
        >
          <Icon name="close" className="h-4 w-4" />
        </button>
        {children}
      </div>
    </div>,
    document.body
  )
}

export function DialogHeader({ className, children }: { className?: string; children: React.ReactNode }) {
  return <div className={cn('flex flex-col space-y-1.5 p-6 pb-4 pr-14', className)}>{children}</div>
}

export function DialogFooter({ className, children }: { className?: string; children: React.ReactNode }) {
  return <div className={cn('flex flex-wrap justify-end gap-2 p-6 pt-2', className)}>{children}</div>
}

export function DialogTitle({ className, children, id }: { className?: string; children: React.ReactNode; id?: string }) {
  return (
    <div id={id} className={cn('text-base font-semibold leading-tight tracking-tight', className)}>
      {children}
    </div>
  )
}

export function DialogDescription({ className, children }: { className?: string; children: React.ReactNode }) {
  return <div className={cn('text-sm leading-relaxed text-muted-foreground', className)}>{children}</div>
}
