import { useState, type ReactNode } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { Icon } from '../components/icons'
import { Alert, AlertDescription } from '../components/ui/alert'
import { Badge } from '../components/ui/badge'
import { Button } from '../components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '../components/ui/table'
import { api } from '../lib/api'
import { fmtSize, fmtTime } from '../lib/format'
import type { Backups, Filesystem, Operation, SnapshotEntry, StorageOverview, VaultStorage } from '../lib/storage'

const number = new Intl.NumberFormat()
const size = (bytes?: number | null) => bytes == null ? '—' : (bytes < 0 ? '−' : '') + fmtSize(Math.abs(bytes))
const time = (at?: number | null) => fmtTime(at ?? 0)

function Metrics({ items }: { items: [string, ReactNode][] }) {
  return <dl className="grid grid-cols-2 gap-x-4 gap-y-4 lg:grid-cols-3">
    {items.map(([label, value]) => (
      <div key={label}>
        <dt className="text-xs text-muted-foreground">{label}</dt>
        <dd className="mt-1 break-words text-sm font-medium tabular-nums">{value}</dd>
      </div>
    ))}
  </dl>
}

function Notice({ children, error = false }: { children: ReactNode; error?: boolean }) {
  return <Alert variant={error ? 'destructive' : 'default'}><AlertDescription>{children}</AlertDescription></Alert>
}

function Disk({ label, disk }: { label: string; disk: Filesystem }) {
  return (
    <div className="space-y-2 rounded-lg border border-border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
        <span className="font-medium">{label}</span>
        {disk.level !== 'normal' && (
          <Badge variant={disk.level === 'critical' ? 'destructive' : 'warning'}>
            {disk.level === 'critical' ? 'Critical capacity' : 'Capacity warning'}
          </Badge>
        )}
      </div>
      <p className="break-all font-mono text-xs text-muted-foreground">{disk.path}</p>
      <div className="flex justify-between gap-2 text-xs tabular-nums">
        <span>{size(disk.available_bytes)} available of {size(disk.capacity_bytes)}</span>
        <span>{disk.used_percent.toFixed(1)}% used</span>
      </div>
      <progress
        aria-label={`${label} capacity used`}
        max={100}
        value={disk.used_percent}
        className={`block h-2 w-full overflow-hidden rounded bg-muted accent-brand ${disk.level === 'critical' ? 'accent-red-400' : disk.level === 'warning' ? 'accent-amber-400' : ''}`}
      />
    </div>
  )
}

function Overview({ data }: { data: StorageOverview }) {
  const r = data.reconciliation
  return (
    <Card>
      <CardHeader>
        <CardTitle>Storage overview</CardTitle>
        <CardDescription>Measured {time(data.refreshed_at)}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-5">
        <div className="grid gap-3 lg:grid-cols-2">
          {data.primary_filesystems.map((disk, i) => <Disk key={disk.path} label={i === 0 ? 'Primary filesystem' : 'Additional primary filesystem'} disk={disk} />)}
          {data.backup_filesystem && data.separate_backup_filesystem !== false && <Disk label="Backup filesystem" disk={data.backup_filesystem} />}
        </div>
        <Metrics items={[
          ['Primary storage', size(data.primary_bytes)],
          ['Backup repository', size(data.backup_repository_bytes)],
          ['SQLite and sidecars', size(data.database_bytes)],
          ['Manifest storage', size(data.manifest_bytes)],
          ['Physical chunk storage', size(data.physical_chunk_bytes)],
          ['Unique on-disk chunks', number.format(data.unique_chunks)],
          ['Current files · logical', size(data.current_logical_bytes)],
          ['Retained revisions · logical', size(data.retained_revision_logical_bytes)],
          ['Compression savings', size(data.compression_savings_bytes)],
          ['Deduplication savings', size(data.deduplication_savings_bytes)],
          ['Files and revisions', `${number.format(data.file_count)} files · ${number.format(data.revision_count)} revisions`],
          ['Vaults', number.format(data.vault_count)],
        ]} />
        <details className="rounded-lg border border-border p-3 text-sm">
          <summary className="cursor-pointer font-medium">
            Object inventory {r.missing_chunks + r.mismatched_chunks + r.missing_manifests + r.orphan_chunks + r.orphan_manifests + r.invalid_current_manifests + r.unindexed_vault_links > 0 && '· Needs review'}
          </summary>
          <div className="mt-3">
            <Metrics items={[
              ['SQLite chunk inventory', `${number.format(r.indexed_chunks)} · ${size(r.indexed_chunk_bytes)}`],
              ['Unindexed chunks', `${number.format(r.orphan_chunks)} · ${size(r.orphan_chunk_bytes)}`],
              ['Missing chunks', number.format(r.missing_chunks)],
              ['Chunk size mismatches', number.format(r.mismatched_chunks)],
              ['Missing manifests', number.format(r.missing_manifests)],
              ['Unindexed manifests', number.format(r.orphan_manifests)],
              ['Unreadable current manifests', number.format(r.invalid_current_manifests)],
              ['Unindexed vault chunk links', number.format(r.unindexed_vault_links)],
              ['Other files in chunk storage', size(r.other_object_bytes)],
              ['Temporary object files', size(r.temporary_bytes)],
            ]} />
          </div>
        </details>
        {data.warnings.map((warning) => <Notice key={warning}>{warning}</Notice>)}
      </CardContent>
    </Card>
  )
}

const columns = [
  ['name', 'Vault'],
  ['file_count', 'Files'],
  ['revision_count', 'Revisions'],
  ['current_logical_bytes', 'Current logical'],
  ['referenced_chunk_bytes', 'Referenced chunks'],
  ['history_chunk_bytes', 'History-only chunks'],
  ['last_modified_at', 'Last modified'],
] as const
type Column = (typeof columns)[number][0]

function Vaults({ data }: { data: VaultStorage[] }) {
  const [sort, setSort] = useState<{ key: Column; descending: boolean }>({ key: 'name', descending: false })
  const rows = [...data].sort((a, b) => {
    const left = a[sort.key]
    const right = b[sort.key]
    const value = typeof left === 'string' && typeof right === 'string'
      ? left.localeCompare(right)
      : Number(left ?? 0) - Number(right ?? 0)
    return (sort.descending ? -value : value) || a.name.localeCompare(b.name)
  })
  return (
    <Card>
      <CardHeader>
        <CardTitle>Vault storage</CardTitle>
        <CardDescription>Each vault counts shared chunks once. Summing referenced storage across vaults can exceed the server’s physical chunk storage.</CardDescription>
      </CardHeader>
      <CardContent>
        <Table>
          <TableHeader><TableRow>
            {columns.map(([key, label]) => (
              <TableHead key={key} aria-sort={sort.key === key ? (sort.descending ? 'descending' : 'ascending') : 'none'}>
                <button className="inline-flex items-center gap-1 whitespace-nowrap hover:text-foreground"
                  onClick={() => setSort({ key, descending: sort.key === key && !sort.descending })}>
                  {label}{sort.key === key && <Icon name={sort.descending ? 'arrow-down' : 'arrow-up'} className="h-3 w-3" />}
                </button>
              </TableHead>
            ))}
          </TableRow></TableHeader>
          <TableBody>
            {rows.map((row) => <TableRow key={row.vault_id} className="whitespace-nowrap tabular-nums">
              <TableCell className="font-medium">{row.name}</TableCell>
              <TableCell>{number.format(row.file_count)}</TableCell>
              <TableCell>{number.format(row.revision_count)}</TableCell>
              <TableCell>{size(row.current_logical_bytes)}</TableCell>
              <TableCell>{size(row.referenced_chunk_bytes)}</TableCell>
              <TableCell>{size(row.history_chunk_bytes)}</TableCell>
              <TableCell>{time(row.last_modified_at)}</TableCell>
            </TableRow>)}
            {rows.length === 0 && <TableRow><TableCell colSpan={7} className="text-muted-foreground">No vaults found.</TableCell></TableRow>}
          </TableBody>
        </Table>
      </CardContent>
    </Card>
  )
}

const operations: Record<Operation['action'], string> = {
  create: 'Create backup',
  verify: 'Verify snapshot',
  gc_dry_run: 'Garbage collection dry run',
}

function OperationResult({ job }: { job: Operation }) {
  if (job.error) return <Notice error>{operations[job.action]} failed. {job.error}</Notice>
  if (!job.finished_at) return <Notice><span role="status">{operations[job.action]} running since {time(job.started_at)}.</span></Notice>
  if (job.action === 'gc_dry_run' && job.result) {
    return <Notice>{number.format(job.result.unreferenced_objects ?? 0)} unreferenced objects. {number.format(job.result.grace_objects ?? 0)} awaiting grace, {number.format(job.result.eligible_objects ?? 0)} eligible ({size(job.result.eligible_bytes)}).</Notice>
  }
  return <Notice>{job.action === 'create' ? 'Backup created' : 'Snapshot verified'} at {time(job.finished_at)}.</Notice>
}

function SnapshotStatus({ row }: { row: SnapshotEntry }) {
  const issue = row.error ?? row.verification?.error
  if (issue) return <span className="block max-w-sm"><Badge variant="destructive">Failed</Badge><span className="mt-1 block break-words text-xs text-muted-foreground">{issue}</span></span>
  if (row.verification) return <Badge variant="success" title={time(row.verification.at)}>Verified</Badge>
  return <Badge variant="secondary">Unverified</Badge>
}

const health: Record<Backups['health'], string> = {
  unconfigured: 'Unconfigured',
  attention: 'Needs attention',
  available: 'Snapshots available',
  legacy_verified: 'Legacy backups verified',
  awaiting_backup: 'Awaiting first backup',
}

type BackupAction = 'create' | 'gc' | { verify: string }

function BackupPanel({ data, busy, run }: { data: Backups; busy: boolean; run: (action: BackupAction) => void }) {
  const last = data.last_success
  const disk = data.inventory?.filesystem
  const operation = data.operation ?? data.last_operation
  const rows = data.inventory?.snapshots ?? []
  const latestVerifiedLegacy = rows.find((row) => !row.snapshot && !row.error && row.verification && !row.verification.error)
  return (
    <Card>
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <CardTitle>Backups</CardTitle>
            <Badge variant={data.health === 'attention' ? 'warning' : data.health === 'available' || data.health === 'legacy_verified' ? 'success' : 'secondary'}>{health[data.health]}</Badge>
          </div>
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" size="sm" disabled={!data.destination || busy} onClick={() => run('gc')}>Dry-run garbage collection</Button>
            <Button size="sm" disabled={!data.destination || busy} onClick={() => run('create')}>Create backup</Button>
          </div>
        </div>
        <CardDescription>{data.destination ? <span className="break-all font-mono">{data.destination}</span> : 'No backup destination configured'}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-5">
        <Metrics items={[
          ['Last successful backup', time(last?.completed_at ?? latestVerifiedLegacy?.created_at)],
          ['Next scheduled backup', data.enabled ? time(data.next_scheduled_at) : 'Schedule disabled'],
          ['Retained incremental snapshots', `${number.format(data.retained_snapshots)} / ${number.format(data.retention_limit)}`],
          ['Backup repository', size(data.inventory?.repository_bytes)],
          ['Destination space available', disk ? `${size(disk.available_bytes)} of ${size(disk.capacity_bytes)}` : '—'],
          ['Estimated incremental savings', size(data.inventory?.incremental_savings_bytes)],
          ['Last backup duration', last ? `${(last.duration_ms / 1000).toFixed(1)} s` : '—'],
          ['Last copied / reused', last ? `${size(last.copied_bytes)} / ${size(last.reused_bytes)}` : '—'],
          ['Last database snapshot', size(last?.database_bytes)],
        ]} />
        {disk && disk.level !== 'normal' && <Notice error={disk.level === 'critical'}>Backup filesystem is {disk.used_percent.toFixed(1)}% used.</Notice>}
        {data.inventory?.error && <Notice>{data.inventory.error}</Notice>}
        {data.last_backup_error && <Notice error>Last backup error. {data.last_backup_error}</Notice>}
        {operation && <OperationResult job={operation} />}
        <Table>
          <TableHeader><TableRow>
            <TableHead>Snapshot</TableHead>
            <TableHead>Created</TableHead>
            <TableHead>Verification</TableHead>
            <TableHead>New objects</TableHead>
            <TableHead><span className="sr-only">Actions</span></TableHead>
          </TableRow></TableHeader>
          <TableBody>
            {rows.map((row) => <TableRow key={row.id}>
              <TableCell className="min-w-36">
                <span className="break-all font-mono text-xs">{row.id}</span>
                {!row.snapshot && !row.error && <div><Badge variant="outline">Legacy</Badge></div>}
              </TableCell>
              <TableCell className="whitespace-nowrap">{time(row.created_at)}</TableCell>
              <TableCell><SnapshotStatus row={row} /></TableCell>
              <TableCell className="whitespace-nowrap">{size(row.snapshot?.copied_bytes)}</TableCell>
              <TableCell className="text-right"><Button size="sm" variant="outline" disabled={busy || !!row.error} onClick={() => run({ verify: row.id })} aria-label={`Verify ${row.id}`}>Verify</Button></TableCell>
            </TableRow>)}
            {rows.length === 0 && <TableRow><TableCell colSpan={5} className="text-muted-foreground">No snapshots found.</TableCell></TableRow>}
          </TableBody>
        </Table>
      </CardContent>
    </Card>
  )
}

export default function StoragePage() {
  const client = useQueryClient()
  const storage = useQuery({ queryKey: ['storage-admin', 'usage'], queryFn: api.storage, refetchInterval: (q) => q.state.data?.refreshing ? 1000 : 15000 })
  const vaults = useQuery({ queryKey: ['storage-admin', 'vaults'], queryFn: api.vaultStorage, refetchInterval: (q) => q.state.data?.refreshing ? 1000 : 15000 })
  const backups = useQuery({ queryKey: ['storage-admin', 'backups'], queryFn: api.backups, refetchInterval: (q) => q.state.data?.operation || q.state.data?.refreshing ? 1000 : 10000 })
  const update = () => client.invalidateQueries({ queryKey: ['storage-admin'] })
  const refresh = useMutation({ mutationFn: api.refreshStorage, onSettled: update, onError: (e) => toast.error(e.message) })
  const backupAction = useMutation({
    mutationFn: (action: BackupAction) => action === 'create' ? api.createBackup() : action === 'gc' ? api.dryRunBackupGc() : api.verifyBackup(action.verify),
    onSettled: update,
    onError: (e) => toast.error(e.message),
  })
  const busy = backupAction.isPending || !!backups.data?.operation
  const errors = [storage.error?.message, storage.data?.error, vaults.error?.message, backups.error?.message].filter((e): e is string => !!e)
  const refreshing = refresh.isPending || !!storage.data?.refreshing
  return (
    <div className="space-y-4">
      <div className="flex items-center justify-end">
        <Button variant="outline" size="sm" disabled={refreshing} onClick={() => refresh.mutate()}>
          <Icon name="refresh" /> {refreshing ? 'Refreshing storage…' : 'Refresh storage'}
        </Button>
      </div>
      {[...new Set(errors)].map((error) => <Notice error key={error}>{error}</Notice>)}
      {storage.data?.data ? <Overview data={storage.data.data} /> : (storage.isLoading || refreshing) && <Skeleton className="h-44 w-full" />}
      {backups.data && <BackupPanel data={backups.data} busy={busy} run={backupAction.mutate} />}
      {vaults.data?.data && <Vaults data={vaults.data.data} />}
    </div>
  )
}
