import { useState, type FormEvent } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type Vault } from '../lib/api'
import { useVaults } from '../lib/hooks'
import { useAuth } from '../lib/auth'
import { shortId } from '../lib/format'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Label } from '../components/ui/label'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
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

function copy(text: string, label = 'Copied to clipboard') {
  navigator.clipboard.writeText(text).then(
    () => toast.success(label),
    () => toast.error('Copy failed')
  )
}

function configFor(v: Vault) {
  return [
    `server_url = "${window.location.origin}"`,
    `vault_id = "${v.id}"`,
    'username = "<username>"',
    'token = "<api-token>"',
    'vault_path = "/path/to/local/vault"',
  ].join('\n')
}

export default function VaultsPage() {
  const { user } = useAuth()
  const isAdmin = user?.role === 'admin'
  const qc = useQueryClient()
  const { data: vaults, isLoading, error, refetch } = useVaults()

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

  const closeNew = (open: boolean) => {
    setNewOpen(open)
    if (!open) setNewName('')
  }

  const submitNew = (e: FormEvent) => {
    e.preventDefault()
    if (!newName.trim()) return
    createMut.mutate(newName.trim())
  }

  if (isLoading) {
    return (
      <Card>
        <CardContent className="space-y-3 p-6">
          <Skeleton className="h-9 w-40" />
          {[...Array(3)].map((_, i) => (
            <Skeleton key={i} className="h-10 w-full" />
          ))}
        </CardContent>
      </Card>
    )
  }

  if (error) {
    return (
      <Card>
        <CardContent className="flex flex-col items-center gap-3 px-6 py-12 text-center">
          <Icon name="alert" className="h-5 w-5 text-red-300" />
          <div>
            <div className="text-sm font-medium">Couldn't load vaults</div>
            <p className="mt-1 text-sm text-muted-foreground">{(error as Error).message}</p>
          </div>
          <Button variant="outline" size="sm" onClick={() => refetch()}>
            Try again
          </Button>
        </CardContent>
      </Card>
    )
  }

  const list = vaults ?? []

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-xs tabular-nums text-muted-foreground">
          {list.length} {list.length === 1 ? 'vault' : 'vaults'} on this server
        </p>
        {isAdmin && (
          <Button size="sm" onClick={() => setNewOpen(true)}>
            <Icon name="plus" />
            New vault
          </Button>
        )}
      </div>

      <Card className="overflow-hidden">
        {list.length === 0 ? (
          <CardContent className="flex flex-col items-center px-6 py-14 text-center">
            <div className="mb-4 grid h-11 w-11 place-items-center rounded-xl border border-border bg-surface text-muted-foreground">
              <Icon name="vaults" className="h-5 w-5" />
            </div>
            <div className="text-sm font-medium">No vaults yet</div>
            <p className="mt-1.5 max-w-sm text-sm leading-relaxed text-muted-foreground">
              {isAdmin
                ? 'Create a vault to keep files, versions, and locks separate for a project or team.'
                : 'Ask a server administrator to create a vault for your project.'}
            </p>
            {isAdmin && (
              <Button size="sm" className="mt-5" onClick={() => setNewOpen(true)}>
                <Icon name="plus" />
                Create vault
              </Button>
            )}
          </CardContent>
        ) : (
          <Table className="min-w-[520px]">
            <TableHeader>
              <TableRow>
                <TableHead>Vault</TableHead>
                <TableHead>Vault ID</TableHead>
                <TableHead className="w-40 text-right">
                  <span className="sr-only">Actions</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {list.map((v) => (
                <TableRow key={v.id}>
                  <TableCell>
                    <div className="flex items-center gap-2.5">
                      <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-border bg-surface text-muted-foreground">
                        <Icon name="vaults" className="h-4 w-4" />
                      </div>
                      <span className="font-medium text-foreground">{v.name}</span>
                    </div>
                  </TableCell>
                  <TableCell>
                    <Badge
                      variant="secondary"
                      className="max-w-[16rem] truncate font-mono text-[11px] font-normal"
                      title={v.id}
                    >
                      {shortId(v.id)}
                    </Badge>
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
        )}
      </Card>

      {/* New vault dialog */}
      <Dialog open={newOpen} onOpenChange={closeNew}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>New vault</DialogTitle>
            <DialogDescription>
              Vaults keep files, version history, and locks separate from other projects.
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={submitNew} className="space-y-4 px-6 pb-2">
            <div className="space-y-2">
              <Label htmlFor="vault-name">Name</Label>
              <Input
                id="vault-name"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                placeholder="e.g. Mechanical CAD"
                maxLength={128}
                autoFocus
                required
              />
            </div>
            <DialogFooter className="px-0 pb-0">
              <Button type="button" variant="outline" onClick={() => closeNew(false)}>
                Cancel
              </Button>
              <Button type="submit" disabled={createMut.isPending || !newName.trim()}>
                {createMut.isPending ? 'Creating…' : 'Create vault'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      {/* Client setup dialog */}
      <Dialog open={setupVault !== null} onOpenChange={(o) => !o && setSetupVault(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Client setup</DialogTitle>
            <DialogDescription>
              Use these values with <code className="font-mono text-xs">pdm-cli setup</code> or in
              your client <code className="font-mono text-xs">client.toml</code> for{' '}
              <span className="font-medium text-foreground">{setupVault?.name}</span>.
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3 px-6 pb-2">
            <pre className="scrollbar-subtle overflow-x-auto rounded-lg border border-border/80 bg-surface/80 p-3.5 font-mono text-xs leading-relaxed text-foreground/90">
              {setupVault ? configFor(setupVault) : ''}
            </pre>
            <p className="text-xs leading-relaxed text-muted-foreground">
              Using the vault UUID keeps the config valid even if the vault name changes. Each
              client needs its own API token or login.
            </p>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setSetupVault(null)}>
              Close
            </Button>
            <Button
              onClick={() => setupVault && copy(configFor(setupVault), 'Client config copied')}
            >
              <Icon name="copy" />
              Copy config
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
