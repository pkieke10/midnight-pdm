import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api } from '../lib/api'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '../components/ui/card'
import { Separator } from '../components/ui/separator'

function copy(text: string) {
  navigator.clipboard.writeText(text).then(
    () => toast.success('Copied to clipboard'),
    () => toast.error('Copy failed')
  )
}

export default function AccountPage() {
  const { user } = useAuth()

  const [pw1, setPw1] = useState('')
  const [pw2, setPw2] = useState('')
  const [ttl, setTtl] = useState('30')
  const [sessionToken, setSessionToken] = useState<{ token: string; days: number } | null>(null)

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
    mutationFn: () => api.createSession(ttl ? Number(ttl) : undefined),
    onSuccess: (res) => {
      setSessionToken({ token: res.token, days: res.expires_in_days })
      toast.success('Session token created')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const submitPw = (e: FormEvent) => {
    e.preventDefault()
    if (!pw1) {
      toast.error('Password cannot be empty')
      return
    }
    if (pw1 !== pw2) {
      toast.error('Passwords do not match')
      return
    }
    setPwMut.mutate(pw1)
  }

  return (
    <div className="max-w-xl space-y-6">
      <Card>
        <CardHeader>
          <CardTitle>Account</CardTitle>
          <CardDescription>Your server account details.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="flex items-center justify-between text-sm">
            <span className="text-muted-foreground">Username</span>
            <span className="font-medium">{user?.username}</span>
          </div>
          <div className="flex items-center justify-between text-sm">
            <span className="text-muted-foreground">Role</span>
            <Badge variant={user?.role === 'admin' ? 'default' : 'secondary'}>{user?.role}</Badge>
          </div>
          <div className="flex items-center justify-between text-sm">
            <span className="text-muted-foreground">User ID</span>
            <span>#{user?.id}</span>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Change password</CardTitle>
          <CardDescription>Set a new password for password-based login.</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={submitPw} className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="new-pw">New password</Label>
              <Input
                id="new-pw"
                type="password"
                value={pw1}
                onChange={(e) => setPw1(e.target.value)}
                autoComplete="new-password"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="confirm-pw">Confirm password</Label>
              <Input
                id="confirm-pw"
                type="password"
                value={pw2}
                onChange={(e) => setPw2(e.target.value)}
                autoComplete="new-password"
              />
            </div>
            <Button type="submit" disabled={setPwMut.isPending}>
              {setPwMut.isPending ? 'Updating…' : 'Update password'}
            </Button>
          </form>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Session token</CardTitle>
          <CardDescription>
            Create a long-lived API token for use with the CLI or daemon.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex items-end gap-3">
            <div className="w-40 space-y-2">
              <Label htmlFor="ttl">TTL (days)</Label>
              <Input id="ttl" type="number" min={1} value={ttl} onChange={(e) => setTtl(e.target.value)} />
            </div>
            <Button onClick={() => sessionMut.mutate()} disabled={sessionMut.isPending}>
              {sessionMut.isPending ? 'Creating…' : 'Generate token'}
            </Button>
          </div>
          {sessionToken && (
            <>
              <Separator />
              <div className="space-y-2">
                <div className="text-sm text-muted-foreground">
                  Token (expires in {sessionToken.days} day{sessionToken.days === 1 ? '' : 's'}):
                </div>
                <div className="flex items-center gap-2">
                  <code className="flex-1 overflow-x-auto rounded-md border bg-muted/50 p-3 font-mono text-xs break-all">
                    {sessionToken.token}
                  </code>
                  <Button variant="outline" size="sm" onClick={() => copy(sessionToken.token)}>
                    Copy
                  </Button>
                </div>
              </div>
            </>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
