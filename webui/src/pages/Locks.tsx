import { useState, type FormEvent } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type LockEntry } from '../lib/api'
import { useVaults, useChangeStream } from '../lib/hooks'
import { useAuth } from '../lib/auth'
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
} from '../components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../components/ui/table'

function fmtTime(unix: number) {
  if (!unix) return '—'
  return new Date(unix * 1000).toLocaleString()
}

export default function LocksPage() {
  const { user } = useAuth()
  const isAdmin = user?.role === 'admin'
  const { data: vaults } = useVaults()
  const qc = useQueryClient()

  const [vaultId, setVaultId] = useState<number | null>(null)
  const effectiveVault = vaultId ?? vaults?.[0]?.id ?? null
  useChangeStream(effectiveVault)

  const [forceTarget, setForceTarget] = useState<LockEntry | null>(null)
  const [reason, setReason] = useState('')

  const locksQuery = useQuery({
    queryKey: ['locks', effectiveVault],
    queryFn: () => api.listLocks(effectiveVault as number),
    enabled: effectiveVault != null,
  })

  const forceMut = useMutation({
    mutationFn: () => api.forceUnlock(effectiveVault as number, forceTarget!.path, reason.trim()),
    onSuccess: () => {
      toast.success('Lock force-released')
      qc.invalidateQueries({ queryKey: ['locks', effectiveVault] })
      setForceTarget(null)
      setReason('')
    },
    onError: (e: Error) => toast.error(e.message),
  })

  const submitForce = (e: FormEvent) => {
    e.preventDefault()
    if (!reason.trim()) {
      toast.error('A reason is required')
      return
    }
    forceMut.mutate()
  }

  const now = Date.now() / 1000

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <div className="w-64">
          <Select
            value={effectiveVault != null ? String(effectiveVault) : ''}
            onValueChange={(v) => setVaultId(Number(v))}
          >
            {(vaults ?? []).map((v) => (
              <option key={v.id} value={v.id}>
                {v.name} (#{v.id})
              </option>
            ))}
          </Select>
        </div>
        <span className="text-sm text-muted-foreground">
          {(locksQuery.data ?? []).length} active lock(s)
        </span>
      </div>

      <Card>
        {locksQuery.isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(4)].map((_, i) => (
              <Skeleton key={i} className="h-8 w-full" />
            ))}
          </CardContent>
        ) : locksQuery.error ? (
          <CardContent className="p-6 text-destructive">{(locksQuery.error as Error).message}</CardContent>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Path</TableHead>
                <TableHead>Owner</TableHead>
                <TableHead>Device</TableHead>
                <TableHead>Expires</TableHead>
                <TableHead>Status</TableHead>
                {isAdmin && <TableHead className="w-32" />}
              </TableRow>
            </TableHeader>
            <TableBody>
              {(locksQuery.data ?? []).length === 0 && (
                <TableRow>
                  <TableCell colSpan={isAdmin ? 6 : 5} className="text-center text-muted-foreground">
                    No active locks.
                  </TableCell>
                </TableRow>
              )}
              {(locksQuery.data ?? []).map((l) => {
                const expired = l.expires_at > 0 && l.expires_at < now
                return (
                  <TableRow key={l.path}>
                    <TableCell className="font-mono text-xs">{l.path}</TableCell>
                    <TableCell>{l.owner_user}</TableCell>
                    <TableCell className="font-mono text-xs">{l.owner_device}</TableCell>
                    <TableCell className="text-muted-foreground">{fmtTime(l.expires_at)}</TableCell>
                    <TableCell>
                      {expired ? <Badge variant="warning">expired</Badge> : <Badge variant="success">held</Badge>}
                    </TableCell>
                    {isAdmin && (
                      <TableCell className="text-right">
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            setForceTarget(l)
                            setReason('')
                          }}
                        >
                          Force unlock
                        </Button>
                      </TableCell>
                    )}
                  </TableRow>
                )
              })}
            </TableBody>
          </Table>
        )}
      </Card>

      {/* Force unlock confirm dialog */}
      <Dialog open={forceTarget !== null} onOpenChange={(o) => !o && setForceTarget(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Force unlock</DialogTitle>
            <DialogDescription>
              Release the lock on <code className="rounded bg-muted px-1 font-mono text-xs">{forceTarget?.path}</code>{' '}
              held by {forceTarget?.owner_user} ({forceTarget?.owner_device}). This action is logged.
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={submitForce} className="space-y-4 px-6 pb-2">
            <div className="space-y-2">
              <Label htmlFor="reason">Reason</Label>
              <Input
                id="reason"
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder="Why is this lock being broken?"
                autoFocus
              />
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setForceTarget(null)}>
                Cancel
              </Button>
              <Button type="submit" variant="destructive" disabled={forceMut.isPending}>
                {forceMut.isPending ? 'Unlocking…' : 'Force unlock'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  )
}
