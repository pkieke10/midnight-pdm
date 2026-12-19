import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Alert, AlertDescription } from '../components/ui/alert'
import { Icon, type IconName } from '../components/icons'
import { cn } from '../lib/utils'

const FEATURES: { icon: IconName; title: string; detail: string }[] = [
  {
    icon: 'vaults',
    title: 'Vaults',
    detail: 'Separate stores for each project or team.',
  },
  {
    icon: 'locks',
    title: 'Lease-based locks',
    detail: 'See who holds a file before editing.',
  },
  {
    icon: 'history',
    title: 'Manifest history',
    detail: 'Browse and download every committed version.',
  },
]

export default function LoginPage() {
  const { login } = useAuth()
  const [username, setUsername] = useState('')
  const [secret, setSecret] = useState('')
  const [mode, setMode] = useState<'password' | 'token'>('password')
  const [showSecret, setShowSecret] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const mutation = useMutation({
    mutationFn: () => login(username.trim(), secret, mode),
    onSuccess: () => toast.success('Signed in'),
    onError: (e: Error) => setError(e.message || 'Login failed'),
  })

  const switchMode = (next: 'password' | 'token') => {
    if (next === mode) return
    setMode(next)
    setSecret('')
    setShowSecret(false)
    setError(null)
  }

  const submit = (e: FormEvent) => {
    e.preventDefault()
    setError(null)
    if (!username.trim() || !secret) {
      setError(mode === 'password' ? 'Username and password are required.' : 'Username and API token are required.')
      return
    }
    mutation.mutate()
  }

  return (
    <div className="relative flex min-h-screen items-center justify-center overflow-hidden bg-background px-4 py-10 sm:px-6">
      <div
        className="pointer-events-none absolute inset-x-0 top-0 h-[32rem] bg-[radial-gradient(60%_70%_at_50%_0%,hsl(208_55%_55%/0.12),transparent_72%)]"
        aria-hidden="true"
      />
      <div className="relative grid w-full max-w-5xl items-center gap-10 lg:grid-cols-[minmax(0,1fr)_minmax(360px,420px)] lg:gap-16">
        <section className="hidden lg:block">
          <div className="mb-7 flex items-center gap-3">
            <img
              src="/ui/logo.svg"
              alt=""
              className="h-12 w-12 rounded-xl border border-input/60 shadow-panel"
            />
            <div>
              <div className="text-sm font-semibold tracking-tight">Midnight PDM</div>
              <div className="text-xs text-muted-foreground">Server console</div>
            </div>
          </div>
          <h1 className="max-w-lg text-4xl font-semibold leading-[1.12] tracking-[-0.025em] text-foreground">
            Your vaults, locks, and file history in one place.
          </h1>
          <p className="mt-4 max-w-md text-[15px] leading-relaxed text-muted-foreground">
            Sign in to manage server vaults, inspect committed files, and review who holds a lock
            across devices.
          </p>

          <dl className="mt-10 max-w-md space-y-5">
            {FEATURES.map((f) => (
              <div key={f.title} className="flex items-start gap-3.5">
                <div className="mt-0.5 grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-border bg-card text-brand">
                  <Icon name={f.icon} className="h-4 w-4" />
                </div>
                <div>
                  <dt className="text-sm font-medium text-foreground">{f.title}</dt>
                  <dd className="mt-0.5 text-sm leading-relaxed text-muted-foreground">{f.detail}</dd>
                </div>
              </div>
            ))}
          </dl>
        </section>

        <section className="mx-auto w-full max-w-md">
          <div className="mb-6 flex items-center gap-3 lg:hidden">
            <img src="/ui/logo.svg" alt="" className="h-10 w-10 rounded-lg border border-input/60" />
            <div>
              <div className="text-sm font-semibold tracking-tight">Midnight PDM</div>
              <div className="text-xs text-muted-foreground">Server console</div>
            </div>
          </div>

          <div className="rounded-2xl border border-border bg-card/95 p-6 shadow-overlay sm:p-7">
            <div className="mb-5">
              <h2 className="text-lg font-semibold tracking-tight">Sign in</h2>
              <p className="mt-1 text-sm text-muted-foreground">
                Use your server account or a long-lived API token.
              </p>
            </div>

            <div
              className="mb-5 grid grid-cols-2 gap-1 rounded-lg border border-border/70 bg-surface p-1"
              role="group"
              aria-label="Authentication method"
            >
              {(['password', 'token'] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  aria-pressed={mode === m}
                  onClick={() => switchMode(m)}
                  className={cn(
                    'h-8 rounded-md px-3 text-sm font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70',
                    mode === m
                      ? 'bg-accent text-foreground shadow-sm'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  {m === 'password' ? 'Password' : 'API token'}
                </button>
              ))}
            </div>

            <form onSubmit={submit} className="space-y-4" noValidate>
              <div className="space-y-2">
                <Label htmlFor="username">Username</Label>
                <Input
                  id="username"
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  autoComplete="username"
                  autoCapitalize="none"
                  spellCheck={false}
                  placeholder="e.g. admin"
                  className="h-10"
                  autoFocus
                />
              </div>

              <div className="space-y-2">
                <Label htmlFor="secret">{mode === 'password' ? 'Password' : 'API token'}</Label>
                <div className="relative">
                  <Input
                    id="secret"
                    type={showSecret ? 'text' : 'password'}
                    value={secret}
                    onChange={(e) => setSecret(e.target.value)}
                    autoComplete={mode === 'password' ? 'current-password' : 'off'}
                    autoCapitalize="none"
                    spellCheck={false}
                    placeholder={mode === 'password' ? 'Your password' : 'Paste your token'}
                    className="h-10 pr-10"
                  />
                  <button
                    type="button"
                    onClick={() => setShowSecret((v) => !v)}
                    aria-label={showSecret ? 'Hide credential' : 'Show credential'}
                    className="absolute inset-y-0 right-0 grid w-10 place-items-center rounded-r-md text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    <Icon name={showSecret ? 'eye-off' : 'eye'} className="h-4 w-4" />
                  </button>
                </div>
              </div>

              {error && (
                <Alert variant="destructive">
                  <Icon name="alert" className="h-4 w-4" />
                  <AlertDescription>{error}</AlertDescription>
                </Alert>
              )}

              <Button type="submit" size="lg" className="mt-1 h-10 w-full" disabled={mutation.isPending}>
                {mutation.isPending ? 'Signing in…' : 'Sign in'}
              </Button>
            </form>

            <p className="mt-5 text-center text-xs leading-relaxed text-muted-foreground">
              Your session token is stored in this browser.
            </p>
          </div>
        </section>
      </div>
    </div>
  )
}
