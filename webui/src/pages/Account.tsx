import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api } from '../lib/api'
import { useAuth } from '../lib/auth'
import { shortId } from '../lib/format'
import { Button, buttonVariants } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '../components/ui/card'
import { Icon } from '../components/icons'
import { cn } from '../lib/utils'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../components/ui/dialog'

function copy(text: string, label = 'Copied to clipboard') {
  navigator.clipboard.writeText(text).then(
    () => toast.success(label),
    () => toast.error('Copy failed')
  )
}

function SecretInput({
  id,
  value,
  onChange,
  autoComplete,
  'aria-describedby': describedBy,
  invalid,
}: {
  id: string
  value: string
  onChange: (value: string) => void
  autoComplete: string
  'aria-describedby'?: string
  invalid?: boolean
}) {
  const [show, setShow] = useState(false)
  return (
    <div className="relative">
      <Input
        id={id}
        type={show ? 'text' : 'password'}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        autoComplete={autoComplete}
        aria-describedby={describedBy}
        aria-invalid={invalid || undefined}
        className={cn('pr-10', invalid && 'border-red-400/60')}
      />
      <button
        type="button"
        onClick={() => setShow((v) => !v)}
        aria-label={show ? 'Hide password' : 'Show password'}
        className="absolute inset-y-0 right-0 grid w-10 place-items-center rounded-r-md text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
      >
        <Icon name={show ? 'eye-off' : 'eye'} className="h-4 w-4" />
      </button>
    </div>
  )
}

interface UpdateInfo {
  tag: string
  url: string
  published_at: string
  current_version: string
  assets: { name: string; browser_download_url: string; size: number }[]
}

function versionParts(value: string) {
  const match = value.trim().replace(/^[vV]/, '').split('+')[0]
  const [core, prerelease] = match.split('-', 2)
  const numbers = core.split('.').map((part) => Number.parseInt(part, 10))
  if (numbers.some((part) => !Number.isFinite(part))) return null
  return { numbers, prerelease }
}

function isNewerVersion(latest: string, current: string) {
  const a = versionParts(latest)
  const b = versionParts(current)
  if (!a || !b) return false
  for (let i = 0; i < Math.max(a.numbers.length, b.numbers.length); i += 1) {
    const av = a.numbers[i] ?? 0
    const bv = b.numbers[i] ?? 0
    if (av !== bv) return av > bv
  }
  if (a.prerelease === b.prerelease) return false
  if (!a.prerelease) return true
  if (!b.prerelease) return false
  return a.prerelease.localeCompare(b.prerelease, undefined, { numeric: true }) > 0
}

function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return ''
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`
}

function releaseDate(value: string) {
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? null : date.toLocaleDateString()
}

export default function AccountPage() {
  const { user } = useAuth()

  const [pw1, setPw1] = useState('')
  const [pw2, setPw2] = useState('')
  const [ttl, setTtl] = useState('30')
  const [sessionToken, setSessionToken] = useState<{ token: string; days: number } | null>(null)

  const [updateOpen, setUpdateOpen] = useState(false)
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null)
  const [updateError, setUpdateError] = useState<string | null>(null)
  const [updateChecking, setUpdateChecking] = useState(false)

  const setPwMut = useMutation({
    mutationFn: (password: string) => api.setPassword(password),
    onSuccess: () => {
      toast.success('Password updated')
      setPw1('')
      setPw2('')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const sessionMut = useMutation({
    mutationFn: () => api.createSession(Number(ttl)),
    onSuccess: (res) => {
      setSessionToken({ token: res.token, days: res.expires_in_days })
      toast.success('Session token created')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const updateMut = useMutation({
    mutationFn: () => api.getUpdateLatest(),
    onSuccess: (info) => {
      setUpdateInfo(info)
      setUpdateError(null)
      setUpdateOpen(true)
    },
    onError: (e: Error) => {
      setUpdateError(e.message)
      setUpdateOpen(true)
    },
    onSettled: () => setUpdateChecking(false),
  })

  const pwTooShort = pw1.length > 0 && pw1.length < 8
  const pwMismatch = pw2.length > 0 && pw1 !== pw2
  const pwValid = pw1.length >= 8 && pw1 === pw2

  const submitPw = (e: FormEvent) => {
    e.preventDefault()
    if (pw1.length < 8) {
      toast.error('Password must be at least 8 characters')
      return
    }
    if (pw1 !== pw2) {
      toast.error('Passwords do not match')
      return
    }
    setPwMut.mutate(pw1)
  }

  const ttlNum = Number(ttl)
  const ttlValid = Number.isInteger(ttlNum) && ttlNum >= 1 && ttlNum <= 3650

  const submitSession = (e: FormEvent) => {
    e.preventDefault()
    if (!ttlValid) {
      toast.error('Token lifetime must be between 1 and 3650 days')
      return
    }
    sessionMut.mutate()
  }

  const checkUpdates = () => {
    setUpdateChecking(true)
    setUpdateInfo(null)
    setUpdateError(null)
    updateMut.mutate()
  }

  const role = user?.role ?? 'member'

  return (
    <div className="grid items-start gap-5 lg:grid-cols-2">
      <div className="space-y-5">
        <Card>
          <CardHeader>
            <CardTitle>Profile</CardTitle>
            <CardDescription>Your account on this PDM server.</CardDescription>
          </CardHeader>
          <CardContent>
            <div className="flex items-center gap-3.5">
              <div className="grid h-11 w-11 shrink-0 place-items-center rounded-xl border border-input bg-secondary text-base font-semibold text-foreground">
                {user?.username.slice(0, 1).toUpperCase() || '?'}
              </div>
              <div className="min-w-0">
                <div className="truncate text-[15px] font-semibold tracking-tight">{user?.username}</div>
                <div className="mt-1">
                  <Badge variant={role === 'admin' ? 'default' : role === 'readonly' ? 'warning' : 'secondary'}>
                    {role}
                  </Badge>
                </div>
              </div>
            </div>
            <dl className="mt-5 space-y-3 border-t border-border pt-4 text-sm">
              <div className="flex items-center justify-between gap-4">
                <dt className="text-muted-foreground">User ID</dt>
                <dd className="font-mono text-xs text-foreground" title={user?.id}>
                  {user?.id ? shortId(user.id) : '—'}
                </dd>
              </div>
              <div className="flex items-center justify-between gap-4">
                <dt className="text-muted-foreground">Authentication</dt>
                <dd className="text-xs text-muted-foreground">Password or API token</dd>
              </div>
            </dl>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Change password</CardTitle>
            <CardDescription>Set a new password for password-based sign in.</CardDescription>
          </CardHeader>
          <CardContent>
            <form onSubmit={submitPw} className="space-y-4" noValidate>
              <div className="space-y-2">
                <Label htmlFor="new-pw">New password</Label>
                <SecretInput
                  id="new-pw"
                  value={pw1}
                  onChange={setPw1}
                  autoComplete="new-password"
                  aria-describedby="new-pw-help"
                  invalid={pwTooShort}
                />
                <p
                  id="new-pw-help"
                  className={cn(
                    'text-xs leading-relaxed',
                    pwTooShort ? 'text-red-300' : 'text-muted-foreground'
                  )}
                >
                  Use at least 8 characters.
                </p>
              </div>
              <div className="space-y-2">
                <Label htmlFor="confirm-pw">Confirm password</Label>
                <SecretInput
                  id="confirm-pw"
                  value={pw2}
                  onChange={setPw2}
                  autoComplete="new-password"
                  aria-describedby="confirm-pw-help"
                  invalid={pwMismatch}
                />
                {pwMismatch && (
                  <p id="confirm-pw-help" className="text-xs leading-relaxed text-red-300">
                    Passwords do not match.
                  </p>
                )}
              </div>
              <Button type="submit" disabled={setPwMut.isPending || !pwValid}>
                {setPwMut.isPending ? 'Updating…' : 'Update password'}
              </Button>
            </form>
          </CardContent>
        </Card>
      </div>

      <div className="space-y-5">
        <Card>
          <CardHeader>
            <CardTitle>Session token</CardTitle>
            <CardDescription>
              Create a long-lived token for the CLI or daemon. It grants your account access until it
              expires.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-5">
            <form onSubmit={submitSession} className="flex flex-wrap items-end gap-3" noValidate>
              <div className="space-y-2">
                <Label htmlFor="ttl">Lifetime (days)</Label>
                <Input
                  id="ttl"
                  type="number"
                  min={1}
                  max={3650}
                  step={1}
                  value={ttl}
                  onChange={(e) => setTtl(e.target.value)}
                  aria-describedby="ttl-help"
                  aria-invalid={!ttlValid || undefined}
                  className={cn('w-32', !ttlValid && 'border-red-400/60')}
                />
              </div>
              <Button
                type="submit"
                disabled={sessionMut.isPending || !ttlValid}
                className="h-9"
              >
                {sessionMut.isPending ? 'Generating…' : 'Generate token'}
              </Button>
              <p
                id="ttl-help"
                className={cn(
                  'w-full text-xs leading-relaxed',
                  ttlValid ? 'text-muted-foreground' : 'text-red-300'
                )}
              >
                The server accepts 1 to 3650 days (10 years).
              </p>
            </form>

            {sessionToken && (
              <div className="rounded-lg border border-brand/20 bg-brand/[0.06] p-4">
                <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
                  <div className="text-xs font-medium text-brand">New session token</div>
                  <Badge variant="secondary">
                    expires in {sessionToken.days} day{sessionToken.days === 1 ? '' : 's'}
                  </Badge>
                </div>
                <code className="block select-all break-all rounded-md border border-border/80 bg-surface/90 p-3 font-mono text-xs leading-relaxed text-foreground">
                  {sessionToken.token}
                </code>
                <div className="mt-3 flex items-start justify-between gap-3">
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    Copy it now. You will not be able to view it again after leaving this page.
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    className="shrink-0"
                    onClick={() => copy(sessionToken.token, 'Session token copied')}
                  >
                    <Icon name="copy" className="h-3.5 w-3.5" />
                    Copy
                  </Button>
                </div>
              </div>
            )}

            <div className="rounded-lg border border-border/80 bg-surface/60 p-3.5 text-xs leading-relaxed text-muted-foreground">
              Tokens are shown only once. Store them like passwords and prefer the shortest lifetime
              that fits the device or script.
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle>Software update</CardTitle>
            <CardDescription>
              Check the latest published release and download an installer or package for your device.
            </CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <Button
              onClick={checkUpdates}
              disabled={updateChecking}
              variant="outline"
              className="w-full sm:w-auto"
              aria-live="polite"
            >
              {updateChecking ? (
                <>
                  <Icon name="refresh" className="mr-2 h-4 w-4 animate-spin" />
                  Checking…
                </>
              ) : (
                <>
                  <Icon name="refresh" className="mr-2 h-4 w-4" />
                  Check for updates
                </>
              )}
            </Button>

            <Dialog open={updateOpen} onOpenChange={setUpdateOpen}>
              <DialogContent className="max-w-lg">
                <DialogHeader>
                  <DialogTitle>Software Update</DialogTitle>
                  <DialogDescription>
                    {updateInfo ? (
                      <>
                        {isNewerVersion(updateInfo.tag, updateInfo.current_version)
                          ? 'An update is available.'
                          : 'You’re up to date.'}{' '}
                        Current{' '}
                        <span className="font-mono text-foreground">
                          v{updateInfo.current_version}
                        </span>{' '}
                        · latest <span className="font-mono text-foreground">{updateInfo.tag}</span>
                        {releaseDate(updateInfo.published_at) && (
                          <> · published {releaseDate(updateInfo.published_at)}</>
                        )}
                      </>
                    ) : (
                      updateError
                        ? 'Could not retrieve release information.'
                        : 'No release information available.'
                    )}
                  </DialogDescription>
                </DialogHeader>

                {updateError && (
                  <div className="mb-4 rounded-lg border border-red-500/30 bg-red-500/10 p-3 text-sm text-red-300">
                    <strong>Error:</strong> {updateError}
                  </div>
                )}

                {updateInfo && isNewerVersion(updateInfo.tag, updateInfo.current_version) && (
                  <div className="space-y-3">
                    {updateInfo.assets.length > 0 ? (
                      <div className="divide-y divide-border overflow-hidden rounded-lg border border-border/80 bg-surface/60">
                        {updateInfo.assets.map((asset) => (
                          <a
                            key={asset.name}
                            href={asset.browser_download_url}
                            target="_blank"
                            rel="noopener noreferrer"
                            className="flex min-w-0 items-center justify-between gap-3 px-3.5 py-3 text-sm transition-colors hover:bg-accent/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70"
                          >
                            <span className="min-w-0 break-all font-mono text-xs text-foreground">
                              {asset.name}
                            </span>
                            <span className="shrink-0 text-xs text-muted-foreground">
                              {formatBytes(asset.size) || 'Download'}
                            </span>
                          </a>
                        ))}
                      </div>
                    ) : (
                      <p className="rounded-lg border border-border/80 bg-surface/60 p-3 text-sm text-muted-foreground">
                        This release has no downloadable assets. Open the release page for details.
                      </p>
                    )}
                    <p className="text-xs leading-relaxed text-muted-foreground">
                      The web console can’t replace the server or desktop app for you. Download the
                      matching package, install it on the machine you want to update, then restart
                      its PDM services.
                    </p>
                  </div>
                )}

                {updateInfo && !isNewerVersion(updateInfo.tag, updateInfo.current_version) && (
                  <p className="rounded-lg border border-border/80 bg-surface/60 p-3 text-sm text-muted-foreground">
                    This installation is already on the latest release. No update is needed.
                  </p>
                )}

                <DialogFooter>
                  <Button variant="outline" onClick={() => setUpdateOpen(false)}>
                    Close
                  </Button>
                  {updateInfo?.url && isNewerVersion(updateInfo.tag, updateInfo.current_version) && (
                    <a
                      href={updateInfo.url}
                      target="_blank"
                      rel="noopener noreferrer"
                      className={buttonVariants()}
                    >
                      View on GitHub
                    </a>
                  )}
                  {updateError && (
                    <Button
                      onClick={() => {
                        setUpdateOpen(false)
                        checkUpdates()
                      }}
                    >
                      Try again
                    </Button>
                  )}
                </DialogFooter>
              </DialogContent>
            </Dialog>
          </CardContent>
        </Card>
      </div>
    </div>
  )
}
