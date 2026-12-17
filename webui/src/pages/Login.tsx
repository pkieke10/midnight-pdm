import { useState, type FormEvent } from 'react'
import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '../components/ui/card'
import { Alert, AlertDescription } from '../components/ui/alert'

export default function LoginPage() {
  const { login } = useAuth()
  const [username, setUsername] = useState('')
  const [secret, setSecret] = useState('')
  const [mode, setMode] = useState<'password' | 'token'>('password')
  const [error, setError] = useState<string | null>(null)

  const mutation = useMutation({
    mutationFn: () => login(username.trim(), secret, mode),
    onSuccess: () => toast.success('Logged in'),
    onError: (e: Error) => setError(e.message || 'Login failed'),
  })

  const submit = (e: FormEvent) => {
    e.preventDefault()
    setError(null)
    if (!username.trim() || !secret) {
      setError('Username and credential are required')
      return
    }
    mutation.mutate()
  }

  return (
    <div className="flex min-h-screen items-center justify-center bg-background p-4">
      <Card className="w-full max-w-sm">
        <CardHeader className="items-center text-center">
          <img src="/ui/logo.png" alt="Midnight PDM" className="mb-2 h-16 w-16 rounded-lg" />
          <CardTitle className="text-xl">Midnight PDM</CardTitle>
          <CardDescription>Server admin console</CardDescription>
        </CardHeader>
        <CardContent>
          <form onSubmit={submit} className="space-y-4">
            <div className="space-y-2">
              <Label htmlFor="username">Username</Label>
              <Input
                id="username"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                autoComplete="username"
                autoFocus
              />
            </div>
            <div className="space-y-2">
              <div className="flex items-center justify-between">
                <Label htmlFor="secret">{mode === 'password' ? 'Password' : 'API Token'}</Label>
                <div className="flex gap-1 text-xs">
                  <button
                    type="button"
                    className={mode === 'password' ? 'text-primary' : 'text-muted-foreground hover:text-foreground'}
                    onClick={() => setMode('password')}
                  >
                    Password
                  </button>
                  <span className="text-muted-foreground">/</span>
                  <button
                    type="button"
                    className={mode === 'token' ? 'text-primary' : 'text-muted-foreground hover:text-foreground'}
                    onClick={() => setMode('token')}
                  >
                    Token
                  </button>
                </div>
              </div>
              <Input
                id="secret"
                type={mode === 'password' ? 'password' : 'text'}
                value={secret}
                onChange={(e) => setSecret(e.target.value)}
                autoComplete={mode === 'password' ? 'current-password' : 'off'}
              />
            </div>
            {error && (
              <Alert variant="destructive">
                <AlertDescription>{error}</AlertDescription>
              </Alert>
            )}
            <Button type="submit" className="w-full" disabled={mutation.isPending}>
              {mutation.isPending ? 'Signing in…' : 'Sign in'}
            </Button>
          </form>
        </CardContent>
      </Card>
    </div>
  )
}
