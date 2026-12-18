import { useEffect, useMemo, useState, type FormEvent } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type LockEntry } from '../lib/api'
import { useVaultSelection, useChangeStream } from '../lib/hooks'
import { useAuth } from '../lib/auth'
import { fmtTime } from '../lib/format'
import { Button, buttonVariants } from '../components/ui/button'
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

export default function LocksPage() {
  const { user } = useAuth()
  const isAdmin = user?.role === 'admin'
  const qc = useQueryClient()
  const {
    vaults,
    vaultId: effectiveVault,
    selectVault,
    isLoading: vaultsLoading,
    error: vaultsError,
  } = useVaultSelection()
  useChangeStream(effectiveVault)

  const [search, setSearch] = useState('')
  const [forceTarget, setForceTarget] = useState<LockEntry | null>(null)
  const [reason, setReason] = useState('')

  useEffect(() => {
    setForceTarget(null)
    setReason('')
  }, [effectiveVault])

  const locksQuery = useQuery({
    queryKey: ['locks', effectiveVault],
    queryFn: () => api.listLocks(effectiveVault as string),
    enabled: effectiveVault != null,
  })

  const forceMut = useMutation({
    mutationFn: () => api.forceUnlock(effectiveVault as string, forceTarget!.path, reason.trim()),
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
  const allLocks = locksQuery.data ?? []

  const rows = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return allLocks
    return allLocks.filter((l) =>
      [l.path, l.owner_user, l.owner_device].some((v) => v.toLowerCase().includes(q))
    )
  }, [allLocks, search])

  const expiredCount = allLocks.filter((l) => l.expires_at > 0 && l.expires_at < now).length
  const activeCount = allLocks.length - expiredCount

  if (vaultsLoading) {
    return (
      <Card>
        <CardContent className="space-y-3 p-6">
          {[...Array(4)].map((_, i) => (
            <Skeleton key={i} className="h-9 w-full" />
          ))}
        </CardContent>
      </Card>
    )
  }

  if (vaultsError) {
    return (
      <Card>
        <CardContent className="flex flex-col items-center gap-2 px-6 py-12 text-center">
          <Icon name="alert" className="h-5 w-5 text-red-300" />
          <div className="text-sm font-medium">Couldn't load vaults</div>
          <p className="max-w-sm text-sm text-muted-foreground">{(vaultsError as Error).message}</p>
        </CardContent>
      </Card>
    )
  }

  if (effectiveVault == null) {
    return (
      <Card>
        <CardContent className="flex flex-col items-center px-6 py-14 text-center">
          <div className="mb-4 grid h-11 w-11 place-items-center rounded-xl border border-border bg-surface text-muted-foreground">
            <Icon name="locks" className="h-5 w-5" />
          </div>
          <div className="text-sm font-medium">No vaults yet</div>
          <p className="mt-1.5 max-w-sm text-sm leading-relaxed text-muted-foreground">
            {isAdmin
              ? 'Create a vault before reviewing file leases.'
              : 'Ask a server administrator to create a vault for your project.'}
          </p>
          {isAdmin && (
            <a href="#/vaults" className={cn(buttonVariants({ size: 'sm' }), 'mt-5')}>
              <Icon name="plus" />
              Open vaults
            </a>
          )}
        </CardContent>
      </Card>
    )
  }

  const heldCountLabel =
    expiredCount > 0
      ? `${activeCount} active, ${expiredCount} expired`
      : `${allLocks.length} ${allLocks.length === 1 ? 'lease' : 'leases'}`

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2.5">
        <Select
          aria-label="Vault"
          className="w-full sm:w-56"
          value={String(effectiveVault)}
          onValueChange={selectVault}
        >
          {vaults.map((v) => (
            <option key={v.id} value={v.id}>
              {v.name}
            </option>
          ))}
        </Select>

        <div className="relative min-w-[12rem] flex-1 sm:max-w-xs">
          <Icon
            name="search"
            className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            type="search"
            aria-label="Search locks"
            placeholder="Search path, owner, or device"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                setSearch('')
                e.currentTarget.blur()
              }
            }}
            className="pl-9"
          />
        </div>

        <div className="ml-auto flex items-center gap-1.5 pl-1">
          <span className="text-xs tabular-nums text-muted-foreground" aria-live="polite">
            {search.trim() ? `${rows.length} of ${allLocks.length}` : heldCountLabel}
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={() => locksQuery.refetch()}
            disabled={locksQuery.isFetching}
            aria-label="Refresh locks"
            title="Refresh locks"
          >
            <Icon name="refresh" className={locksQuery.isFetching ? 'animate-spin' : ''} />
          </Button>
        </div>
      </div>

      <Card className="overflow-hidden">
        {locksQuery.isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(4)].map((_, i) => (
              <div key={i} className="flex items-center gap-4">
                <Skeleton className="h-4 w-1/3" />
                <Skeleton className="h-4 w-24" />
                <Skeleton className="ml-auto h-4 w-28" />
                <Skeleton className="h-5 w-16" />
              </div>
            ))}
          </CardContent>
        ) : locksQuery.error ? (
          <CardContent className="flex flex-col items-center gap-3 px-6 py-12 text-center">
            <Icon name="alert" className="h-5 w-5 text-red-300" />
            <div>
              <div className="text-sm font-medium">Couldn't load locks</div>
              <p className="mt-1 text-sm text-muted-foreground">{(locksQuery.error as Error).message}</p>
            </div>
            <Button variant="outline" size="sm" onClick={() => locksQuery.refetch()}>
              Try again
            </Button>
          </CardContent>
        ) : (
          <Table className="min-w-[700px]">
            <TableHeader>
              <TableRow>
                <TableHead>Path</TableHead>
                <TableHead>Owner</TableHead>
                <TableHead>Device</TableHead>
                <TableHead className="w-44">Expires</TableHead>
                <TableHead className="w-28">Status</TableHead>
                {isAdmin && (
                  <TableHead className="w-36 text-right">
                    <span className="sr-only">Actions</span>
                  </TableHead>
                )}
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.length === 0 && (
                <TableRow className="hover:bg-transparent">
                  <TableCell colSpan={isAdmin ? 6 : 5} className="px-6 py-14 text-center">
                    <div className="mx-auto mb-3 grid h-10 w-10 place-items-center rounded-lg border border-border bg-surface text-muted-foreground">
                      <Icon name={search.trim() ? 'search' : 'locks'} className="h-[18px] w-[18px]" />
                    </div>
                    <div className="text-sm font-medium">
                      {search.trim()
                        ? `No locks match "${search.trim()}"`
                        : allLocks.length > 0
                          ? 'No matching locks'
                          : 'No active locks'}
                    </div>
                    <p className="mx-auto mt-1 max-w-sm text-sm text-muted-foreground">
                      {search.trim()
                        ? 'Try a different path, owner, or device.'
                        : 'Leases appear here while a client is editing a file. They disappear on unlock or expiry.'}
                    </p>
                    {search.trim() && (
                      <Button variant="outline" size="sm" className="mt-4" onClick={() => setSearch('')}>
                        Clear search
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              )}
              {rows.map((l) => {
                const expired = l.expires_at > 0 && l.expires_at < now
                return (
                  <TableRow key={l.path}>
                    <TableCell className="font-mono text-xs text-foreground">{l.path}</TableCell>
                    <TableCell className="text-sm font-medium">{l.owner_user || '—'}</TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">
                      {l.owner_device || '—'}
                    </TableCell>
                    <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                      {fmtTime(l.expires_at)}
                    </TableCell>
                    <TableCell>
                      {expired ? (
                        <Badge variant="warning">
                          <span className="h-1.5 w-1.5 rounded-full bg-amber-400" />
                          expired
                        </Badge>
                      ) : (
                        <Badge variant="success">
                          <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                          held
                        </Badge>
                      )}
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
              Release this lease immediately. This overrides the current holder and is intended for
              stale or abandoned locks.
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={submitForce} className="space-y-4 px-6 pb-2">
            <div className="rounded-lg border border-border/80 bg-surface/70 p-3.5">
              <div className="break-all font-mono text-xs text-foreground">{forceTarget?.path}</div>
              <div className="mt-1.5 text-xs text-muted-foreground">
                Held by {forceTarget?.owner_user || 'unknown user'}
                {forceTarget?.owner_device ? ` on ${forceTarget.owner_device}` : ''}
              </div>
            </div>
            <div className="space-y-2">
              <Label htmlFor="reason">Reason</Label>
              <Input
                id="reason"
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder="Why is this lock being released?"
                autoFocus
                required
              />
              <p className="text-xs text-muted-foreground">
                Your username and this reason are recorded in the server logs.
              </p>
            </div>
            <DialogFooter className="px-0 pb-0">
              <Button type="button" variant="outline" onClick={() => setForceTarget(null)}>
                Cancel
              </Button>
              <Button
                type="submit"
                variant="destructive"
                disabled={forceMut.isPending || !reason.trim()}
              >
                {forceMut.isPending ? 'Unlocking…' : 'Force unlock'}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  )
}
