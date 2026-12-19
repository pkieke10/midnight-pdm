import { useState, type FormEvent } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type User } from '../lib/api'
import { useAuth } from '../lib/auth'
import { UserPermissions } from './UserPermissions'
import { shortId } from '../lib/format'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
import { Select } from '../components/ui/select'
import { Icon } from '../components/icons'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../components/ui/table'
import { cn } from '../lib/utils'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../components/ui/dropdown-menu'

const ROLES = [
  { value: 'member', label: 'Member', detail: 'Access and file operations depend on vault grants.' },
  { value: 'admin', label: 'Admin', detail: 'Full access, including users, vaults, and force unlock.' },
  { value: 'readonly', label: 'Read only', detail: 'Can browse and download in assigned vaults.' },
] as const

function roleDetail(role: string) {
  return ROLES.find((r) => r.value === role)?.detail ?? ''
}

function roleVariant(role: string): 'default' | 'secondary' | 'warning' {
  if (role === 'admin') return 'default'
  if (role === 'readonly') return 'warning'
  return 'secondary'
}

function copy(text: string) {
  navigator.clipboard.writeText(text).then(
    () => toast.success('Token copied'),
    () => toast.error('Copy failed')
  )
}

export default function UsersPage() {
  const qc = useQueryClient()
  const { user: currentUser } = useAuth()
  const { data: users, isLoading, error, refetch } = useQuery<User[]>({
    queryKey: ['users'],
    queryFn: api.listUsers,
  })

  const [open, setOpen] = useState(false)
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [showPassword, setShowPassword] = useState(false)
  const [role, setRole] = useState('member')
  const [created, setCreated] = useState<{ username: string; role: string; token: string } | null>(null)

  const [resetOpen, setResetOpen] = useState(false)
  const [resetUser, setResetUser] = useState<{ id: string; username: string } | null>(null)
  const [resetPw, setResetPw] = useState('')
  const [resetPw2, setResetPw2] = useState('')
  const [showResetPw, setShowResetPw] = useState(false)
  const [permissionsUserId, setPermissionsUserId] = useState<string | null>(null)
  const permissionsUser = users?.find((user) => user.id === permissionsUserId)

  const createMut = useMutation({
    mutationFn: () =>
      api.createUser({ username: username.trim(), password: password || undefined, role }),
    onSuccess: (u) => {
      toast.success(`User ${u.username} created`)
      qc.invalidateQueries({ queryKey: ['users'] })
      setCreated({ username: u.username, role: u.role, token: u.token })
      setUsername('')
      setPassword('')
      setShowPassword(false)
      setRole('member')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const deleteMut = useMutation({
    mutationFn: (userId: string) => api.deleteUser(userId),
    onSuccess: () => {
      toast.success('User deleted')
      qc.invalidateQueries({ queryKey: ['users'] })
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const resetMut = useMutation({
    mutationFn: () => api.resetUserPassword(resetUser!.id, resetPw),
    onSuccess: () => {
      toast.success(`Password reset for ${resetUser!.username}`)
      setResetOpen(false)
      setResetUser(null)
      setResetPw('')
      setResetPw2('')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const passwordTooShort = password.length > 0 && password.length < 8
  const resetPwTooShort = resetPw.length > 0 && resetPw.length < 8
  const resetPwMismatch = resetPw2.length > 0 && resetPw !== resetPw2
  const resetPwValid = resetPw.length >= 8 && resetPw === resetPw2

  const submit = (e: FormEvent) => {
    e.preventDefault()
    if (!username.trim()) {
      toast.error('Username is required')
      return
    }
    if (passwordTooShort) {
      toast.error('Password must be at least 8 characters')
      return
    }
    createMut.mutate()
  }

  const closeDialog = (next: boolean) => {
    setOpen(next)
    if (!next) {
      setCreated(null)
      setUsername('')
      setPassword('')
      setShowPassword(false)
      setRole('member')
    }
  }

  const handleDelete = (userId: string, uname: string) => {
    if (currentUser?.id === userId) {
      toast.error('Cannot delete yourself')
      return
    }
    if (confirm(`Delete user "${uname}"? This cannot be undone.`)) {
      deleteMut.mutate(userId)
    }
  }

  const openReset = (userId: string, uname: string) => {
    setResetUser({ id: userId, username: uname })
    setResetOpen(true)
  }

  const submitReset = (e: FormEvent) => {
    e.preventDefault()
    if (resetPw.length < 8) {
      toast.error('Password must be at least 8 characters')
      return
    }
    if (resetPw !== resetPw2) {
      toast.error('Passwords do not match')
      return
    }
    resetMut.mutate()
  }

  const list = users ?? []

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-xs tabular-nums text-muted-foreground">
          {list.length} {list.length === 1 ? 'account' : 'accounts'} on this server
        </p>
        <Button size="sm" onClick={() => setOpen(true)}>
          <Icon name="plus" />
          Create user
        </Button>
      </div>

      <Card className="overflow-hidden">
        {isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(4)].map((_, i) => (
              <div key={i} className="flex items-center gap-4">
                <Skeleton className="h-8 w-8 rounded-full" />
                <Skeleton className="h-4 w-40" />
                <Skeleton className="ml-auto h-5 w-16" />
              </div>
            ))}
          </CardContent>
        ) : error ? (
          <CardContent className="flex flex-col items-center gap-3 px-6 py-12 text-center">
            <Icon name="alert" className="h-5 w-5 text-red-300" />
            <div>
              <div className="text-sm font-medium">Couldn't load users</div>
              <p className="mt-1 text-sm text-muted-foreground">{(error as Error).message}</p>
            </div>
            <Button variant="outline" size="sm" onClick={() => refetch()}>
              Try again
            </Button>
          </CardContent>
        ) : (
          <Table className="min-w-[560px]">
            <TableHeader>
              <TableRow>
                <TableHead>User</TableHead>
                <TableHead>Role</TableHead>
                <TableHead>User ID</TableHead>
                <TableHead className="w-36">Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {list.map((u) => (
                <TableRow key={u.id}>
                  <TableCell>
                    <div className="flex items-center gap-2.5">
                      <div className="grid h-8 w-8 shrink-0 place-items-center rounded-full border border-input bg-secondary text-xs font-semibold text-foreground">
                        {u.username.slice(0, 1).toUpperCase() || '?'}
                      </div>
                      <div className="min-w-0">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate font-medium text-foreground">{u.username}</span>
                          {currentUser?.id === u.id && (
                            <span className="text-[11px] text-muted-foreground">you</span>
                          )}
                        </div>
                        <div className="mt-0.5 hidden truncate text-xs text-muted-foreground sm:block">
                          {roleDetail(u.role)}
                        </div>
                      </div>
                    </div>
                  </TableCell>
                  <TableCell>
                    <Badge variant={roleVariant(u.role)}>{u.role}</Badge>
                  </TableCell>
                  <TableCell>
                    <span
                      className="font-mono text-[11px] text-muted-foreground"
                      title={u.id}
                    >
                      {shortId(u.id)}
                    </span>
                  </TableCell>
                  <TableCell>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button variant="ghost" size="icon-sm" aria-label={`Actions for ${u.username}`}>
                          <Icon name="more" className="h-4 w-4" />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent className="w-48">
                        {u.role !== 'admin' && (
                          <DropdownMenuItem onClick={() => setPermissionsUserId(u.id)}>
                            <Icon name="locks" className="h-4 w-4" />
                            Edit permissions
                          </DropdownMenuItem>
                        )}
                        <DropdownMenuItem
                          onClick={() => openReset(u.id, u.username)}
                          disabled={currentUser?.id === u.id}
                        >
                          <Icon name="locks" className="h-4 w-4" />
                          Reset password
                        </DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          onClick={() => handleDelete(u.id, u.username)}
                          disabled={currentUser?.id === u.id}
                          className="text-red-300 focus-visible:bg-red-500/10 focus-visible:text-red-300"
                        >
                          <Icon name="alert" className="h-4 w-4" />
                          Delete user
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </TableCell>
                </TableRow>
              ))}
              {list.length === 0 && (
                <TableRow className="hover:bg-transparent">
                  <TableCell colSpan={4} className="px-6 py-14 text-center">
                    <div className="mx-auto mb-3 grid h-10 w-10 place-items-center rounded-lg border border-border bg-surface text-muted-foreground">
                      <Icon name="users" className="h-[18px] w-[18px]" />
                    </div>
                    <div className="text-sm font-medium">No users yet</div>
                    <p className="mt-1 text-sm text-muted-foreground">
                      Create an account to give someone access.
                    </p>
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        )}
      </Card>

      <Dialog open={open} onOpenChange={closeDialog}>
        <DialogContent>
          {created ? (
            <>
              <DialogHeader>
                <DialogTitle>User created</DialogTitle>
                <DialogDescription>
                  <span className="font-medium text-foreground">{created.username}</span> was
                  created as {created.role}. Copy this API token now; it will not be shown again.
                </DialogDescription>
              </DialogHeader>
              <div className="space-y-3 px-6 pb-2">
                <div className="rounded-lg border border-border/80 bg-surface/80 p-3.5">
                  <div className="mb-2 text-xs font-medium text-muted-foreground">API token</div>
                  <code className="block break-all font-mono text-xs leading-relaxed text-foreground">
                    {created.token}
                  </code>
                </div>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  Store it somewhere safe. The server will not display it again; if the user has a
                  password, they can sign in and generate another token from Account.
                </p>
              </div>
              <DialogFooter>
                <Button variant="outline" onClick={() => closeDialog(false)}>
                  Done
                </Button>
                <Button onClick={() => copy(created.token)}>
                  <Icon name="copy" />
                  Copy token
                </Button>
              </DialogFooter>
            </>
          ) : (
            <>
              <DialogHeader>
                <DialogTitle>Create user</DialogTitle>
                <DialogDescription>
                  Add an account to this server. A fresh API token is generated when the user is
                  created.
                </DialogDescription>
              </DialogHeader>
              <form onSubmit={submit} className="space-y-4 px-6 pb-2">
                <div className="space-y-2">
                  <Label htmlFor="new-username">Username</Label>
                  <Input
                    id="new-username"
                    value={username}
                    onChange={(e) => setUsername(e.target.value)}
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    maxLength={64}
                    autoFocus
                    required
                  />
                </div>
                <div className="space-y-2">
                  <Label htmlFor="new-password">Password (optional)</Label>
                  <div className="relative">
                    <Input
                      id="new-password"
                      type={showPassword ? 'text' : 'password'}
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      autoComplete="new-password"
                      className="pr-10"
                      aria-describedby="new-password-help"
                    />
                    <button
                      type="button"
                      onClick={() => setShowPassword((v) => !v)}
                      aria-label={showPassword ? 'Hide password' : 'Show password'}
                      className="absolute inset-y-0 right-0 grid w-10 place-items-center rounded-r-md text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                    >
                      <Icon name={showPassword ? 'eye-off' : 'eye'} className="h-4 w-4" />
                    </button>
                  </div>
                  <p
                    id="new-password-help"
                    className={cn(
                      'text-xs leading-relaxed',
                      passwordTooShort ? 'text-red-300' : 'text-muted-foreground'
                    )}
                  >
                    At least 8 characters. Leave blank to require token login.
                  </p>
                </div>
                <div className="space-y-2">
                  <Label htmlFor="new-role">Role</Label>
                  <Select id="new-role" value={role} onValueChange={setRole}>
                    {ROLES.map((r) => (
                      <option key={r.value} value={r.value}>
                        {r.label}
                      </option>
                    ))}
                  </Select>
                  <p className="text-xs leading-relaxed text-muted-foreground">{roleDetail(role)}</p>
                </div>
                <DialogFooter className="px-0 pb-0">
                  <Button type="button" variant="outline" onClick={() => closeDialog(false)}>
                    Cancel
                  </Button>
                  <Button
                    type="submit"
                    disabled={createMut.isPending || !username.trim() || passwordTooShort}
                  >
                    {createMut.isPending ? 'Creating…' : 'Create user'}
                  </Button>
                </DialogFooter>
              </form>
            </>
          )}
        </DialogContent>
      </Dialog>

      <Dialog open={resetOpen} onOpenChange={setResetOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Reset password</DialogTitle>
            <DialogDescription>
              Set a new password for <span className="font-medium text-foreground">{resetUser?.username}</span>.
              The user can then sign in with username + password and generate a new API token from Account.
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={submitReset} className="space-y-4 px-6 pb-2">
            <div className="space-y-2">
              <Label htmlFor="reset-pw">New password</Label>
              <div className="relative">
                <Input
                  id="reset-pw"
                  type={showResetPw ? 'text' : 'password'}
                  value={resetPw}
                  onChange={(e) => setResetPw(e.target.value)}
                  autoComplete="new-password"
                  className="pr-10"
                  aria-describedby="reset-pw-help"
                  aria-invalid={resetPwTooShort || undefined}
                />
                <button
                  type="button"
                  onClick={() => setShowResetPw((v) => !v)}
                  aria-label={showResetPw ? 'Hide password' : 'Show password'}
                  className="absolute inset-y-0 right-0 grid w-10 place-items-center rounded-r-md text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                >
                  <Icon name={showResetPw ? 'eye-off' : 'eye'} className="h-4 w-4" />
                </button>
              </div>
              <p
                id="reset-pw-help"
                className={cn(
                  'text-xs leading-relaxed',
                  resetPwTooShort ? 'text-red-300' : 'text-muted-foreground'
                )}
              >
                Use at least 8 characters.
              </p>
            </div>
            <div className="space-y-2">
              <Label htmlFor="reset-pw2">Confirm password</Label>
              <Input
                id="reset-pw2"
                type={showResetPw ? 'text' : 'password'}
                value={resetPw2}
                onChange={(e) => setResetPw2(e.target.value)}
                autoComplete="new-password"
                aria-describedby="reset-pw2-help"
                aria-invalid={resetPwMismatch || undefined}
              />
              {resetPwMismatch && (
                <p id="reset-pw2-help" className="text-xs leading-relaxed text-red-300">
                  Passwords do not match.
                </p>
              )}
            </div>
            <DialogFooter className="px-0 pb-0">
              <Button type="button" variant="outline" onClick={() => setResetOpen(false)}>
                Cancel
              </Button>
              <Button type="submit" disabled={resetMut.isPending || !resetPwValid}>
                {resetMut.isPending ? 'Resetting…' : 'Reset password'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
      {permissionsUser && (
        <UserPermissions key={permissionsUser.id} user={permissionsUser} onClose={() => setPermissionsUserId(null)} />
      )}
    </div>
  )
}
