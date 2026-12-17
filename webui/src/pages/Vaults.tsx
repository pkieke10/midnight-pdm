import { useState, type FormEvent } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type Vault } from '../lib/api'
import { useVaults } from '../lib/hooks'
import { useAuth } from '../lib/auth'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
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

export default function VaultsPage() {
  const { user } = useAuth()
  const isAdmin = user?.role === 'admin'
  const qc = useQueryClient()
  const { data: vaults, isLoading, error } = useVaults()

  const [newOpen, setNewOpen] = useState(false)
  const [newName, setNewName] = useState('')
  const [setupVault, setSetupVault] = useState<Vault | null>(null)

  const createMut = useMutation({
    mutationFn: (name: string) => api.createVault(name),
    onSuccess: () => {
      toast.success('Vault created')
      qc.invalidateQueries({ queryKey: ['vaults'] })
      setNewOpen(false)
      setNewName('')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const submitNew = (e: FormEvent) => {
    e.preventDefault()
    if (!newName.trim()) return
    createMut.mutate(newName.trim())
  }

  if (isLoading) {
    return (
      <Card>
        <CardContent className="space-y-3 p-6">
          <Skeleton className="h-8 w-full" />
          <Skeleton className="h-8 w-full" />
          <Skeleton className="h-8 w-full" />
        </CardContent>
      </Card>
    )
  }
  if (error) return <Card><CardContent className="p-6 text-destructive">{(error as Error).message}</CardContent></Card>

  return (
    <div className="space-y-4">
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">Vaults</h2>
        {isAdmin && (
          <Dialog open={newOpen} onOpenChange={setNewOpen}>
            <DialogTrigger asChild>
              <Button size="sm">New Vault</Button>
            </DialogTrigger>
            <DialogContent>
              <DialogHeader>
                <DialogTitle>New vault</DialogTitle>
                <DialogDescription>Create a new vault on the server.</DialogDescription>
              </DialogHeader>
              <form onSubmit={submitNew} className="space-y-4 px-6 pb-2">
                <div className="space-y-2">
                  <Label htmlFor="vault-name">Name</Label>
                  <Input
                    id="vault-name"
                    value={newName}
                    onChange={(e) => setNewName(e.target.value)}
                    autoFocus
                  />
                </div>
                <DialogFooter>
                  <Button type="button" variant="outline" onClick={() => setNewOpen(false)}>
                    Cancel
                  </Button>
                  <Button type="submit" disabled={createMut.isPending}>
                    {createMut.isPending ? 'Creating…' : 'Create'}
                  </Button>
                </DialogFooter>
              </form>
            </DialogContent>
          </Dialog>
        )}
      </div>

      <Card>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Name</TableHead>
              <TableHead>ID</TableHead>
              <TableHead className="w-40" />
            </TableRow>
          </TableHeader>
          <TableBody>
            {(vaults ?? []).length === 0 && (
              <TableRow>
                <TableCell colSpan={3} className="text-center text-muted-foreground">
                  No vaults yet.
                </TableCell>
              </TableRow>
            )}
            {(vaults ?? []).map((v) => (
              <TableRow key={v.id}>
                <TableCell className="font-medium">{v.name}</TableCell>
                <TableCell>
                  <Badge variant="secondary">#{v.id}</Badge>
                </TableCell>
                <TableCell className="text-right">
                  <Button variant="outline" size="sm" onClick={() => setSetupVault(v)}>
                    Client setup
                  </Button>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Card>

      {/* Client setup dialog */}
      <Dialog open={setupVault !== null} onOpenChange={(o) => !o && setSetupVault(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Client setup — {setupVault?.name}</DialogTitle>
            <DialogDescription>
              Vault ID: <code className="rounded bg-muted px-1">{setupVault?.id}</code>
            </DialogDescription>
          </DialogHeader>
          <div className="px-6 pb-2">
            <pre className="overflow-x-auto rounded-md border bg-muted/50 p-3 text-xs">
{`server = "https://<your-server>:8443"
vault_id = ${setupVault?.id ?? 0}
username = "<username>"
# token is provided separately (API token / login)`}
            </pre>
          </div>
          <DialogFooter>
            <Button
              variant="outline"
              onClick={() =>
                setupVault &&
                copy(`server = "https://<your-server>:8443"\nvault_id = ${setupVault.id}\nusername = "<username>"\n# token is provided separately (API token / login)`)
              }
            >
              Copy
            </Button>
            <Button onClick={() => setSetupVault(null)}>Close</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
