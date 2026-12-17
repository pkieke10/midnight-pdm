import { useState } from 'react'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Badge } from '../components/ui/badge'
import { Separator } from '../components/ui/separator'
import { cn } from '../lib/utils'
import VaultsPage from './Vaults'
import FilesPage from './Files'
import LocksPage from './Locks'
import UsersPage from './Users'
import AccountPage from './Account'

type Page = 'vaults' | 'files' | 'locks' | 'users' | 'account'

const NAV: { id: Page; label: string; adminOnly?: boolean }[] = [
  { id: 'vaults', label: 'Vaults' },
  { id: 'files', label: 'Files' },
  { id: 'locks', label: 'Locks' },
  { id: 'users', label: 'Users', adminOnly: true },
  { id: 'account', label: 'Account' },
]

export default function Layout() {
  const { user, logout } = useAuth()
  const [page, setPage] = useState<Page>('vaults')
  const isAdmin = user?.role === 'admin'

  return (
    <div className="flex min-h-screen">
      {/* Sidebar */}
      <aside className="flex w-56 flex-col border-r bg-card">
        <div className="flex items-center gap-2 p-4">
          <img src="/ui/logo.png" alt="" className="h-8 w-8 rounded" />
          <div>
            <div className="text-sm font-semibold leading-tight">Midnight PDM</div>
            <div className="text-xs text-muted-foreground">Admin console</div>
          </div>
        </div>
        <Separator />
        <nav className="flex-1 space-y-1 p-2">
          {NAV.filter((n) => !n.adminOnly || isAdmin).map((n) => (
            <button
              key={n.id}
              onClick={() => setPage(n.id)}
              className={cn(
                'w-full rounded-md px-3 py-2 text-left text-sm font-medium transition-colors',
                page === n.id
                  ? 'bg-accent text-foreground'
                  : 'text-muted-foreground hover:bg-accent/50 hover:text-foreground'
              )}
            >
              {n.label}
            </button>
          ))}
        </nav>
      </aside>

      {/* Main */}
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-14 items-center justify-between border-b px-6">
          <div className="text-sm font-medium capitalize">{page}</div>
          <div className="flex items-center gap-3">
            <span className="text-sm text-muted-foreground">
              {user?.username}
              {user?.role && (
                <>
                  {' · '}
                  <Badge variant={isAdmin ? 'default' : 'secondary'} className="align-middle">
                    {user.role}
                  </Badge>
                </>
              )}
            </span>
            <Button variant="outline" size="sm" onClick={logout}>
              Logout
            </Button>
          </div>
        </header>
        <main className="flex-1 p-6">
          {page === 'vaults' && <VaultsPage />}
          {page === 'files' && <FilesPage />}
          {page === 'locks' && <LocksPage />}
          {page === 'users' && isAdmin && <UsersPage />}
          {page === 'account' && <AccountPage />}
        </main>
      </div>
    </div>
  )
}
