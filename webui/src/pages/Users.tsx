import { useState, type FormEvent } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type User } from '../lib/api'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
import { Select } from '../components/ui/select'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '../components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../components/ui/table'

function copy(text: string) {
  navigator.clipboard.writeText(text).then(
    () => toast.success('Copied to clipboard'),
    () => toast.error('Copy failed')
  )
}

export default function UsersPage() {
  const qc = useQueryClient()
  const { data: users, isLoading, error } = useQuery<User[]>({
    queryKey: ['users'],
    queryFn: api.listUsers,
  })

  const [open, setOpen] = useState(false)
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [role, setRole] = useState('user')
  const [createdToken, setCreatedToken] = useState<string | null>(null)

  const createMut = useMutation({
    mutationFn: () => api.createUser({ username: username.trim(), password: password || undefined, role }),
    onSuccess: (u) => {
      toast.success(`User ${u.username} created`)
      qc.invalidateQueries({ queryKey: ['users'] })
      setCreatedToken(u.token)
      setUsername('')
      setPassword('')
      setRole('user')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const submit = (e: FormEvent) => {
    e.preventDefault()
    if (!username.trim()) {
      toast.error('Username is required')
      return
    }
    createMut.mutate()
  }

  const closeDialog = (o: boolean) => {
    setOpen(o)
    if (!o) setCreatedToken(null)
  }

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">Users</h2>
        <Dialog open={open} onOpenChange={closeDialog}>
          <DialogTrigger asChild>
            <Button size="sm">Create user</Button>
          </DialogTrigger>
          <DialogContent>
            {createdToken ? (
              <>
                <DialogHeader>
                  <DialogTitle>User created</DialogTitle>
                  <DialogDescription>
                    Copy this API token now — it is shown only once.
                  </DialogDescription>
                </DialogHeader>
                <div className="px-6 pb-2">
                  <div className="flex items-center gap-2">
                    <code className="flex-1 overflow-x-auto rounded-md border bg-muted/50 p-3 font-mono text-xs break-all">
                      {createdToken}
                    </code>
                    <Button variant="outline" size="sm" onClick={() => copy(createdToken)}>
                      Copy
                    </Button>
                  </div>
                </div>
                <DialogFooter>
                  <Button onClick={() => closeDialog(false)}>Done</Button>
                </DialogFooter>
              </>
            ) : (
              <>
                <DialogHeader>
                  <DialogTitle>Create user</DialogTitle>
                  <DialogDescription>
                    If no password is set, the user must log in with an API token.
                  </DialogDescription>
                </DialogHeader>
                <form onSubmit={submit} className="space-y-4 px-6 pb-2">
                  <div className="space-y-2">
                    <Label htmlFor="new-username">Username</Label>
                    <Input
                      id="new-username"
                      value={username}
                      onChange={(e) => setUsername(e.target.value)}
                      autoFocus
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor="new-password">Password (optional)</Label>
                    <Input
                      id="new-password"
                      type="password"
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor="new-role">Role</Label>
                    <Select id="new-role" value={role} onValueChange={setRole}>
                      <option value="user">user</option>
                      <option value="admin">admin</option>
                    </Select>
                  </div>
                  <DialogFooter>
                    <Button type="button" variant="outline" onClick={() => closeDialog(false)}>
                      Cancel
                    </Button>
                    <Button type="submit" disabled={createMut.isPending}>
                      {createMut.isPending ? 'Creating…' : 'Create'}
                    </Button>
                  </DialogFooter>
                </form>
              </>
            )}
          </DialogContent>
        </Dialog>
      </div>

      <Card>
        {isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(4)].map((_, i) => (
              <Skeleton key={i} className="h-8 w-full" />
            ))}
          </CardContent>
        ) : error ? (
          <CardContent className="p-6 text-destructive">{(error as Error).message}</CardContent>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>ID</TableHead>
                <TableHead>Username</TableHead>
                <TableHead>Role</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(users ?? []).map((u) => (
                <TableRow key={u.id}>
                  <TableCell>
                    <Badge variant="secondary">#{u.id}</Badge>
                  </TableCell>
                  <TableCell className="font-medium">{u.username}</TableCell>
                  <TableCell>
                    <Badge variant={u.role === 'admin' ? 'default' : 'secondary'}>{u.role}</Badge>
                  </TableCell>
                </TableRow>
              ))}
              {(users ?? []).length === 0 && (
                <TableRow>
                  <TableCell colSpan={3} className="text-center text-muted-foreground">
                    No users.
                  </TableCell>
                </TableRow>
              )}
            </TableBody>
          </Table>
        )}
      </Card>
    </div>
  )
}
