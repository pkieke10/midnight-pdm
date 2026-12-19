import { useEffect, useState } from 'react'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Badge } from '../components/ui/badge'
import { Icon, type IconName } from '../components/icons'
import { cn } from '../lib/utils'
import VaultsPage from './Vaults'
import FilesPage from './Files'
import LocksPage from './Locks'
import UsersPage from './Users'
import AccountPage from './Account'
import StoragePage from './Storage'

type Page = 'files' | 'locks' | 'vaults' | 'users' | 'storage' | 'account'
const PAGES: Page[] = ['files', 'locks', 'vaults', 'users', 'storage', 'account']

interface NavItem {
  id: Page
  label: string
  icon: IconName
  adminOnly?: boolean
}

const GROUPS: { label: string; items: NavItem[] }[] = [
  {
    label: 'Workspace',
    items: [
      { id: 'files', label: 'Files', icon: 'files' },
      { id: 'locks', label: 'Locks', icon: 'locks' },
      { id: 'vaults', label: 'Vaults', icon: 'vaults' },
    ],
  },
  {
    label: 'Server',
    items: [
      { id: 'storage', label: 'Storage & Backups', icon: 'storage', adminOnly: true },
      { id: 'users', label: 'Users', icon: 'users', adminOnly: true },
      { id: 'account', label: 'Account', icon: 'account' },
    ],
  },
]

const META: Record<Page, { title: string; description: string }> = {
  files: {
    title: 'Files',
    description: 'Browse tracked files, inspect text previews, and download any version.',
  },
  locks: {
    title: 'Locks',
    description: 'Review active file leases and release stale locks when needed.',
  },
  vaults: {
    title: 'Vaults',
    description: 'Server vaults and client setup details.',
  },
  users: {
    title: 'Users',
    description: 'Accounts, roles, and API tokens for this server.',
  },
  storage: {
    title: 'Storage & Backups',
    description: 'Review disk usage, vault storage, and server snapshots.',
  },
  account: {
    title: 'Account',
    description: 'Your profile, password, and long-lived session tokens.',
  },
}

function pageFromHash(): Page {
  const raw = window.location.hash.replace(/^#\/?/, '').split('?')[0]
  return (PAGES as string[]).includes(raw) ? (raw as Page) : 'files'
}

function Sidebar({
  page,
  isAdmin,
  onNavigate,
  onLogout,
  username,
  role,
}: {
  page: Page
  isAdmin: boolean
  onNavigate: (p: Page) => void
  onLogout: () => void
  username: string
  role: string
}) {
  return (
    <div className="flex h-full w-full flex-col bg-card">
      <div className="flex h-16 shrink-0 items-center gap-3 px-4">
        <img src="/ui/logo.svg" alt="" className="h-9 w-9 rounded-lg border border-input/60" />
        <div className="min-w-0">
          <div className="truncate text-sm font-semibold leading-tight tracking-tight">Midnight PDM</div>
          <div className="mt-0.5 truncate text-[11px] text-muted-foreground">Server console</div>
        </div>
      </div>

      <nav className="flex-1 space-y-5 overflow-y-auto px-2.5 py-4 scrollbar-subtle" aria-label="Primary">
        {GROUPS.map((group) => {
          const items = group.items.filter((n) => !n.adminOnly || isAdmin)
          if (items.length === 0) return null
          return (
            <div key={group.label}>
              <div className="px-2.5 pb-1.5 text-[11px] font-medium text-muted-foreground/80">{group.label}</div>
              <div className="space-y-0.5">
                {items.map((n) => {
                  const active = page === n.id
                  return (
                    <button
                      key={n.id}
                      type="button"
                      aria-current={active ? 'page' : undefined}
                      onClick={() => onNavigate(n.id)}
                      className={cn(
                        'relative flex h-9 w-full items-center gap-2.5 rounded-md px-2.5 text-left text-sm transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70',
                        active
                          ? 'bg-accent font-medium text-foreground'
                          : 'text-muted-foreground hover:bg-accent/50 hover:text-foreground'
                      )}
                    >
                      {active && (
                        <span className="absolute left-0 top-2 h-5 w-0.5 rounded-full bg-brand" aria-hidden="true" />
                      )}
                      <Icon
                        name={n.icon}
                        className={cn('h-[17px] w-[17px]', active ? 'text-brand' : 'text-muted-foreground/80')}
                      />
                      {n.label}
                    </button>
                  )
                })}
              </div>
            </div>
          )
        })}
      </nav>

      <div className="shrink-0 border-t border-border p-3">
        <div className="flex items-center gap-2.5 rounded-lg px-1 py-1">
          <div className="grid h-8 w-8 shrink-0 place-items-center rounded-full border border-input bg-secondary text-xs font-semibold text-foreground">
            {username.slice(0, 1).toUpperCase() || '?'}
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-medium leading-tight">{username}</div>
            <div className="mt-0.5 truncate text-[11px] capitalize text-muted-foreground">{role || 'member'}</div>
          </div>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={onLogout}
            aria-label="Sign out"
            title="Sign out"
          >
            <Icon name="logout" />
          </Button>
        </div>
      </div>
    </div>
  )
}

export default function Layout() {
  const { user, logout } = useAuth()
  const isAdmin = user?.role === 'admin'
  const [page, setPage] = useState<Page>(pageFromHash)
  const [mobileOpen, setMobileOpen] = useState(false)

  const effectivePage: Page = (page === 'users' || page === 'storage') && !isAdmin ? 'files' : page
  const meta = META[effectivePage]

  useEffect(() => {
    const onHash = () => setPage(pageFromHash())
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  }, [])

  useEffect(() => {
    if (!window.location.hash) {
      window.history.replaceState(null, '', `#/${effectivePage}`)
      if (page !== effectivePage) setPage(effectivePage)
    } else if (page !== effectivePage) {
      window.history.replaceState(null, '', `#/${effectivePage}`)
      setPage(effectivePage)
    }
  }, [page, effectivePage])

  useEffect(() => {
    if (!mobileOpen) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMobileOpen(false)
    }
    const prev = document.body.style.overflow
    document.body.style.overflow = 'hidden'
    document.addEventListener('keydown', onKey)
    return () => {
      document.body.style.overflow = prev
      document.removeEventListener('keydown', onKey)
    }
  }, [mobileOpen])

  const navigate = (p: Page) => {
    setPage(p)
    setMobileOpen(false)
    const next = `#/${p}`
    if (window.location.hash !== next) window.location.hash = `/${p}`
  }

  const sidebar = (
    <Sidebar
      page={effectivePage}
      isAdmin={!!isAdmin}
      onNavigate={navigate}
      onLogout={logout}
      username={user?.username ?? ''}
      role={user?.role ?? ''}
    />
  )

  return (
    <div className="flex h-screen overflow-hidden bg-background">
      <aside className="hidden w-60 shrink-0 border-r border-border bg-card md:block">{sidebar}</aside>

      {mobileOpen && (
        <div className="fixed inset-0 z-50 md:hidden">
          <div
            className="absolute inset-0 bg-[#030711]/75 backdrop-blur-sm"
            onClick={() => setMobileOpen(false)}
            aria-hidden="true"
          />
          <aside className="absolute inset-y-0 left-0 w-64 border-r border-border shadow-overlay">
            {sidebar}
          </aside>
        </div>
      )}

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-16 shrink-0 items-center gap-3 border-b border-border bg-background/90 px-4 backdrop-blur md:px-8">
          <Button
            variant="ghost"
            size="icon"
            className="-ml-2 md:hidden"
            onClick={() => setMobileOpen(true)}
            aria-label="Open navigation"
            aria-expanded={mobileOpen}
          >
            <Icon name="menu" className="h-5 w-5" />
          </Button>
          <div className="min-w-0 flex-1">
            <h1 className="truncate text-base font-semibold leading-tight tracking-tight">{meta.title}</h1>
            <p className="mt-0.5 hidden truncate text-xs text-muted-foreground sm:block">{meta.description}</p>
          </div>
          <div className="flex items-center gap-2 md:hidden">
            <Badge variant={isAdmin ? 'default' : 'secondary'}>{user?.role}</Badge>
            <Button variant="ghost" size="icon-sm" onClick={logout} aria-label="Sign out">
              <Icon name="logout" />
            </Button>
          </div>
        </header>

        <main className="min-h-0 flex-1 overflow-y-auto scrollbar-subtle">
          <div className="mx-auto w-full max-w-6xl px-4 py-5 md:px-8 md:py-7">
            {effectivePage === 'files' && <FilesPage />}
            {effectivePage === 'locks' && <LocksPage />}
            {effectivePage === 'vaults' && <VaultsPage />}
            {effectivePage === 'users' && isAdmin && <UsersPage />}
            {effectivePage === 'storage' && isAdmin && <StoragePage />}
            {effectivePage === 'account' && <AccountPage />}
          </div>
        </main>
      </div>
    </div>
  )
}
