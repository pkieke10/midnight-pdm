import { Fragment, useEffect, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, fetchBlob, fetchText, type CheckpointEntry, type FileEntry, type VersionEntry } from '../lib/api'
import { useVaultSelection, useChangeStream } from '../lib/hooks'
import { useAuth } from '../lib/auth'
import { fmtSize, fmtTime, shortId, splitPath } from '../lib/format'
import { Button, buttonVariants } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
import { Select } from '../components/ui/select'
import { ScrollArea } from '../components/ui/scroll-area'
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
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../components/ui/dropdown-menu'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../components/ui/table'
import { cn } from '../lib/utils'
import { DeletionRequests } from './DeletionRequests'

type SortKey = 'rel_path' | 'latest_version' | 'updated_at'

async function downloadFile(vaultId: string, path: string, version?: number) {
  try {
    const blob = await fetchBlob(api.downloadUrl(vaultId, path, version))
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = path.split('/').pop() || 'download'
    document.body.appendChild(a)
    a.click()
    a.remove()
    URL.revokeObjectURL(url)
    toast.success(version ? `Downloading v${version}` : 'Download started')
  } catch (e) {
    toast.error(`Download failed: ${(e as Error).message}`)
  }
}

function copyPath(path: string) {
  navigator.clipboard.writeText(path).then(
    () => toast.success('Path copied'),
    () => toast.error('Copy failed')
  )
}

export default function FilesPage() {
  const { user } = useAuth()
  const isAdmin = user?.role === 'admin'
  const {
    vaults,
    vaultId: effectiveVault,
    selectVault,
    isLoading: vaultsLoading,
    error: vaultsError,
  } = useVaultSelection()
  useChangeStream(effectiveVault)

  const [includeDeleted, setIncludeDeleted] = useState(false)
  const [search, setSearch] = useState('')
  const [sortKey, setSortKey] = useState<SortKey>('rel_path')
  const [sortDir, setSortDir] = useState<1 | -1>(1)
  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(() => new Set(['']))

  const [previewFile, setPreviewFile] = useState<FileEntry | null>(null)
  const [previewText, setPreviewText] = useState<string | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [historyFile, setHistoryFile] = useState<FileEntry | null>(null)
  const [checkpointVersion, setCheckpointVersion] = useState<number | null>(null)
  const [checkpointName, setCheckpointName] = useState('')
  const [checkpointNote, setCheckpointNote] = useState('')
  const [deletionDialog, setDeletionDialog] = useState<{ vaultId: string; path: string | null } | null>(null)

  const searchRef = useRef<HTMLInputElement>(null)
  const previewReq = useRef(0)

  const filesQuery = useQuery({
    queryKey: ['files', effectiveVault, includeDeleted],
    queryFn: () => api.listFiles(effectiveVault as string, includeDeleted),
    enabled: effectiveVault != null,
  })

  const versionsQuery = useQuery({
    queryKey: ['versions', effectiveVault, historyFile?.rel_path],
    queryFn: () => api.listVersions(effectiveVault as string, historyFile!.rel_path),
    enabled: effectiveVault != null && historyFile != null,
  })

  const checkpointsQuery = useQuery({
    queryKey: ['checkpoints', effectiveVault, historyFile?.rel_path],
    queryFn: () => api.listCheckpoints(effectiveVault as string, historyFile!.rel_path),
    enabled: effectiveVault != null && historyFile != null,
  })

  // Close any open dialog when switching vaults.
  useEffect(() => {
    previewReq.current++
    setPreviewFile(null)
    setPreviewText(null)
    setPreviewError(null)
    setHistoryFile(null)
    setCheckpointVersion(null)
    setCheckpointName('')
    setCheckpointNote('')
    setDeletionDialog(null)
    setExpandedFolders(new Set(['']))
  }, [effectiveVault])

  // Press "/" outside a field to jump to path search.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== '/' || e.metaKey || e.ctrlKey || e.altKey) return
      const t = e.target as HTMLElement | null
      if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable)) {
        return
      }
      e.preventDefault()
      searchRef.current?.focus()
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [])

  const closePreview = () => {
    previewReq.current++
    setPreviewFile(null)
    setPreviewText(null)
    setPreviewError(null)
  }

  const openPreview = async (f: FileEntry) => {
    if (effectiveVault == null) return
    const req = ++previewReq.current
    setPreviewFile(f)
    setPreviewText(null)
    setPreviewError(null)
    try {
      const res = await fetchText(api.previewUrl(effectiveVault, f.rel_path))
      if (req !== previewReq.current) return
      if (res.ok) {
        setPreviewText(res.text)
      } else if (res.status === 413) {
        setPreviewError('This file is larger than the 1 MiB preview limit. Download it to view the contents.')
      } else if (res.status === 415) {
        setPreviewError('This looks like a binary file. Download it to view it in its native application.')
      } else {
        setPreviewError(res.text || `Preview failed (HTTP ${res.status}).`)
      }
    } catch (e) {
      if (req !== previewReq.current) return
      setPreviewError(`Preview failed: ${(e as Error).message}`)
    }
  }

  const rows = useMemo(() => {
    let list = filesQuery.data ?? []
    const q = search.trim().toLowerCase()
    if (q) list = list.filter((f) => f.rel_path.toLowerCase().includes(q))
    return [...list].sort((a, b) => {
      let cmp = 0
      if (sortKey === 'rel_path') cmp = a.rel_path.localeCompare(b.rel_path)
      else cmp = (a[sortKey] as number) - (b[sortKey] as number)
      return cmp * sortDir
    })
  }, [filesQuery.data, search, sortKey, sortDir])

  const totalFiles = (filesQuery.data ?? []).length

  const createCheckpoint = async () => {
    if (!effectiveVault || !historyFile || checkpointVersion == null) return
    try {
      await api.createCheckpoint({
        vault_id: effectiveVault,
        path: historyFile.rel_path,
        version: checkpointVersion,
        name: checkpointName,
        note: checkpointNote,
      })
      setCheckpointVersion(null)
      setCheckpointName('')
      setCheckpointNote('')
      await checkpointsQuery.refetch()
      toast.success('Checkpoint saved')
    } catch (e) {
      toast.error(`Could not save checkpoint: ${(e as Error).message}`)
    }
  }

  const updateCheckpointPin = async (checkpoint: CheckpointEntry) => {
    if (!effectiveVault) return
    try {
      await api.setCheckpointPinned(checkpoint.id, effectiveVault, !checkpoint.is_pinned)
      await checkpointsQuery.refetch()
      toast.success(checkpoint.is_pinned ? 'Checkpoint unpinned' : 'Checkpoint pinned')
    } catch (e) {
      toast.error(`Could not update checkpoint: ${(e as Error).message}`)
    }
  }

  const removeCheckpoint = async (checkpoint: CheckpointEntry) => {
    if (!effectiveVault) return
    if (!window.confirm(`Remove checkpoint “${checkpoint.name}” for v${checkpoint.version}?`)) return
    try {
      await api.deleteCheckpoint(checkpoint.id, effectiveVault)
      await checkpointsQuery.refetch()
      toast.success('Checkpoint removed')
    } catch (e) {
      toast.error(`Could not remove checkpoint: ${(e as Error).message}`)
    }
  }

  const groups = useMemo(() => {
    const grouped = new Map<string, FileEntry[]>()
    for (const file of rows) {
      const slash = file.rel_path.lastIndexOf('/')
      const folder = slash < 0 ? '' : file.rel_path.slice(0, slash)
      const entries = grouped.get(folder) ?? []
      entries.push(file)
      grouped.set(folder, entries)
    }
    return [...grouped.entries()].sort(([a], [b]) => a.localeCompare(b))
  }, [rows])

  const toggleFolder = (folder: string) => {
    setExpandedFolders((current) => {
      const next = new Set(current)
      if (next.has(folder)) next.delete(folder)
      else next.add(folder)
      return next
    })
  }

  const toggleSort = (key: SortKey) => {
    if (sortKey === key) setSortDir((d) => (d === 1 ? -1 : 1))
    else {
      setSortKey(key)
      setSortDir(1)
    }
  }

  const sortIcon = (key: SortKey) =>
    sortKey === key ? (
      <Icon name={sortDir === 1 ? 'arrow-up' : 'arrow-down'} className="h-3.5 w-3.5 text-brand" />
    ) : null

  const sortAria = (key: SortKey): 'ascending' | 'descending' | 'none' =>
    sortKey === key ? (sortDir === 1 ? 'ascending' : 'descending') : 'none'

  if (vaultsLoading) {
    return (
      <Card>
        <CardContent className="space-y-3 p-6">
          {[...Array(6)].map((_, i) => (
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
            <Icon name="vaults" className="h-5 w-5" />
          </div>
          <div className="text-sm font-medium">No vaults yet</div>
          <p className="mt-1.5 max-w-sm text-sm leading-relaxed text-muted-foreground">
            {isAdmin
              ? 'Create a vault to start tracking files on this server.'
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

  const previewVault = effectiveVault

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
            ref={searchRef}
            type="search"
            aria-label="Search file paths"
            placeholder="Search paths"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                setSearch('')
                e.currentTarget.blur()
              }
            }}
            className="pl-9 pr-9"
          />
          {search ? (
            <button
              type="button"
              onClick={() => {
                setSearch('')
                searchRef.current?.focus()
              }}
              aria-label="Clear search"
              className="absolute right-1.5 top-1/2 grid h-6 w-6 -translate-y-1/2 place-items-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
            >
              <Icon name="close" className="h-3.5 w-3.5" />
            </button>
          ) : (
            <kbd className="pointer-events-none absolute right-2.5 top-1/2 hidden -translate-y-1/2 rounded border border-border bg-surface px-1.5 py-0.5 font-mono text-[10px] leading-none text-muted-foreground sm:block">
              /
            </kbd>
          )}
        </div>

        <label className="flex h-9 cursor-pointer select-none items-center gap-2 rounded-md border border-border bg-surface/60 px-3 text-sm text-muted-foreground transition-colors hover:border-input hover:text-foreground">
          <input
            type="checkbox"
            checked={includeDeleted}
            onChange={(e) => setIncludeDeleted(e.target.checked)}
            className="h-3.5 w-3.5 rounded border-input accent-brand"
          />
          Include deleted
        </label>
        <Button variant="outline" onClick={() => setDeletionDialog({ vaultId: previewVault, path: null })}>
          Deletion requests
        </Button>

        <div className="ml-auto flex items-center gap-1.5 pl-1">
          <span className="text-xs tabular-nums text-muted-foreground" aria-live="polite">
            {search.trim() ? `${rows.length} of ${totalFiles}` : `${totalFiles}`}{' '}
            {totalFiles === 1 && !search.trim() ? 'file' : 'files'}
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={() => filesQuery.refetch()}
            disabled={filesQuery.isFetching}
            aria-label="Refresh files"
            title="Refresh files"
          >
            <Icon name="refresh" className={filesQuery.isFetching ? 'animate-spin' : ''} />
          </Button>
        </div>
      </div>

      <Card className="overflow-hidden">
        {filesQuery.isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(6)].map((_, i) => (
              <div key={i} className="flex items-center gap-4">
                <Skeleton className="h-4 w-1/3" />
                <Skeleton className="ml-auto h-4 w-12" />
                <Skeleton className="h-4 w-28" />
                <Skeleton className="h-5 w-16" />
              </div>
            ))}
          </CardContent>
        ) : filesQuery.error ? (
          <CardContent className="flex flex-col items-center gap-3 px-6 py-12 text-center">
            <Icon name="alert" className="h-5 w-5 text-red-300" />
            <div>
              <div className="text-sm font-medium">Couldn't load files</div>
              <p className="mt-1 text-sm text-muted-foreground">{(filesQuery.error as Error).message}</p>
            </div>
            <Button variant="outline" size="sm" onClick={() => filesQuery.refetch()}>
              Try again
            </Button>
          </CardContent>
        ) : (
          <Table className="min-w-[640px]">
            <TableHeader>
              <TableRow>
                <TableHead aria-sort={sortAria('rel_path')}>
                  <button
                    type="button"
                    onClick={() => toggleSort('rel_path')}
                    className="inline-flex items-center gap-1 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    Path {sortIcon('rel_path')}
                  </button>
                </TableHead>
                <TableHead className="w-24" aria-sort={sortAria('latest_version')}>
                  <button
                    type="button"
                    onClick={() => toggleSort('latest_version')}
                    className="inline-flex items-center gap-1 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    Version {sortIcon('latest_version')}
                  </button>
                </TableHead>
                <TableHead className="w-44" aria-sort={sortAria('updated_at')}>
                  <button
                    type="button"
                    onClick={() => toggleSort('updated_at')}
                    className="inline-flex items-center gap-1 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                  >
                    Updated {sortIcon('updated_at')}
                  </button>
                </TableHead>
                <TableHead className="w-32">Status</TableHead>
                <TableHead className="w-24 text-right">
                  <span className="sr-only">Actions</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {groups.length === 0 && (
                <TableRow className="hover:bg-transparent">
                  <TableCell colSpan={5} className="px-6 py-14 text-center">
                    <div className="mx-auto mb-3 grid h-10 w-10 place-items-center rounded-lg border border-border bg-surface text-muted-foreground">
                      <Icon name={search.trim() ? 'search' : 'files'} className="h-[18px] w-[18px]" />
                    </div>
                    <div className="text-sm font-medium">
                      {search.trim() ? `No paths match "${search.trim()}"` : 'No tracked files yet'}
                    </div>
                    <p className="mx-auto mt-1 max-w-sm text-sm text-muted-foreground">
                      {search.trim()
                        ? 'Try a shorter search or clear the filter.'
                        : 'Files show up here after a client commits or syncs them to this vault.'}
                    </p>
                    {search.trim() && (
                      <Button variant="outline" size="sm" className="mt-4" onClick={() => setSearch('')}>
                        Clear search
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              )}
              {groups.map(([folder, files]) => {
                const expanded = Boolean(search.trim()) || expandedFolders.has(folder)
                return (
                  <Fragment key={folder || '__vault_root__'}>
                    <TableRow className="bg-surface/45 hover:bg-surface/70">
                      <TableCell colSpan={5} className="py-1.5">
                        <button
                          type="button"
                          aria-expanded={expanded}
                          onClick={() => toggleFolder(folder)}
                          className="flex min-h-8 w-full items-center gap-2 rounded-sm px-1 text-left text-sm font-medium text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70"
                        >
                          <span aria-hidden="true" className="w-4 shrink-0 text-center text-muted-foreground">
                            {expanded ? '▾' : '▸'}
                          </span>
                          <Icon name="files" className="h-4 w-4 shrink-0 text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate">{folder || 'Vault root'}</span>
                          <span className="shrink-0 font-mono text-[11px] font-normal tabular-nums text-muted-foreground">
                            {files.length} {files.length === 1 ? 'file' : 'files'}
                          </span>
                        </button>
                      </TableCell>
                    </TableRow>
                    {expanded && files.map((f) => {
                      const { name } = splitPath(f.rel_path)
                      return (
                  <TableRow key={f.rel_path}>
                    <TableCell className="max-w-0">
                      <div className="min-w-0">
                        <div className="truncate text-[13px] font-medium text-foreground" title={f.rel_path}>
                          {name}
                        </div>
                      </div>
                    </TableCell>
                    <TableCell className="font-mono text-xs text-muted-foreground">v{f.latest_version}</TableCell>
                    <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                      {fmtTime(f.updated_at)}
                    </TableCell>
                    <TableCell>
                      {f.is_deleted ? (
                        <Badge variant="destructive">
                          <span className="h-1.5 w-1.5 rounded-full bg-red-400" />
                          deleted
                        </Badge>
                      ) : (
                        <Badge variant="success">
                          <span className="h-1.5 w-1.5 rounded-full bg-emerald-400" />
                          active
                        </Badge>
                      )}
                    </TableCell>
                    <TableCell>
                      <div className="flex items-center justify-end gap-0.5">
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          onClick={() => downloadFile(previewVault, f.rel_path)}
                          aria-label={`Download latest version of ${f.rel_path}`}
                          title="Download latest"
                        >
                          <Icon name="download" className="h-4 w-4" />
                        </Button>
                        <DropdownMenu>
                          <DropdownMenuTrigger asChild>
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              aria-label={`Actions for ${f.rel_path}`}
                            >
                              <Icon name="more" className="h-4 w-4" />
                            </Button>
                          </DropdownMenuTrigger>
                          <DropdownMenuContent>
                            <DropdownMenuItem onClick={() => openPreview(f)}>
                              <Icon name="preview" className="text-muted-foreground" />
                              Preview
                            </DropdownMenuItem>
                            <DropdownMenuItem onClick={() => setHistoryFile(f)}>
                              <Icon name="history" className="text-muted-foreground" />
                              Version history
                            </DropdownMenuItem>
                            <DropdownMenuItem onClick={() => downloadFile(previewVault, f.rel_path)}>
                              <Icon name="download" className="text-muted-foreground" />
                              Download latest
                            </DropdownMenuItem>
                            <DropdownMenuSeparator />
                            <DropdownMenuItem onClick={() => copyPath(f.rel_path)}>
                              <Icon name="copy" className="text-muted-foreground" />
                              Copy path
                            </DropdownMenuItem>
                            {!f.is_deleted && (
                              <DropdownMenuItem onClick={() => setDeletionDialog({ vaultId: previewVault, path: f.rel_path })}>
                                Request deletion
                              </DropdownMenuItem>
                            )}
                          </DropdownMenuContent>
                        </DropdownMenu>
                      </div>
                    </TableCell>
                  </TableRow>
                      )
                    })}
                  </Fragment>
                )
              })}
            </TableBody>
          </Table>
        )}
      </Card>

      {deletionDialog?.vaultId === previewVault && (
        <DeletionRequests
          key={previewVault}
          vaultId={previewVault}
          isAdmin={isAdmin}
          requestPath={deletionDialog.path}
          onClose={() => setDeletionDialog(null)}
        />
      )}

      {/* Preview dialog */}
      <Dialog open={previewFile !== null} onOpenChange={(o) => !o && closePreview()}>
        <DialogContent className="max-w-3xl">
          <DialogHeader>
            <DialogTitle>File preview</DialogTitle>
            <DialogDescription className="break-all font-mono text-xs">
              {previewFile?.rel_path}
              {previewFile ? ` · latest version (v${previewFile.latest_version})` : ''}
            </DialogDescription>
          </DialogHeader>
          <ScrollArea className="scrollbar-subtle max-h-[60vh] px-6">
            {previewText !== null ? (
              previewText.length === 0 ? (
                <p className="rounded-lg border border-border/70 bg-surface/70 p-4 text-sm text-muted-foreground">
                  This file is empty.
                </p>
              ) : (
                <pre className="whitespace-pre-wrap break-words rounded-lg border border-border/70 bg-surface/80 p-4 font-mono text-xs leading-relaxed text-foreground/90">
                  {previewText}
                </pre>
              )
            ) : previewError ? (
              <div className="flex items-start gap-2.5 rounded-lg border border-amber-400/20 bg-amber-400/[0.06] p-4 text-sm leading-relaxed text-amber-100/90">
                <Icon name="alert" className="mt-0.5 h-4 w-4 shrink-0 text-amber-300" />
                <span>{previewError}</span>
              </div>
            ) : (
              <div className="space-y-2.5 rounded-lg border border-border/70 bg-surface/60 p-4">
                <Skeleton className="h-3.5 w-full" />
                <Skeleton className="h-3.5 w-11/12" />
                <Skeleton className="h-3.5 w-4/5" />
                <Skeleton className="h-3.5 w-2/3" />
              </div>
            )}
          </ScrollArea>
          <DialogFooter className="pt-4">
            <Button variant="outline" onClick={closePreview}>
              Close
            </Button>
            {previewFile && (
              <Button onClick={() => downloadFile(previewVault, previewFile.rel_path)}>
                <Icon name="download" />
                Download latest
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* History dialog */}
      <Dialog open={historyFile !== null} onOpenChange={(o) => !o && setHistoryFile(null)}>
        <DialogContent className="max-w-4xl">
          <DialogHeader>
            <DialogTitle>Version history</DialogTitle>
            <DialogDescription className="break-all font-mono text-xs">
              {historyFile?.rel_path}
            </DialogDescription>
          </DialogHeader>
          <ScrollArea className="scrollbar-subtle max-h-[58vh] px-6">
            {versionsQuery.isLoading ? (
              <div className="space-y-2.5 py-1">
                {[...Array(3)].map((_, i) => (
                  <Skeleton key={i} className="h-9 w-full" />
                ))}
              </div>
            ) : versionsQuery.error ? (
              <div className="flex flex-col items-center gap-2.5 rounded-lg border border-border/70 bg-surface/60 px-4 py-8 text-center">
                <Icon name="alert" className="h-5 w-5 text-red-300" />
                <div className="text-sm">{(versionsQuery.error as Error).message}</div>
                <Button variant="outline" size="sm" onClick={() => versionsQuery.refetch()}>
                  Try again
                </Button>
              </div>
            ) : (
              <div className="overflow-hidden rounded-lg border border-border/70">
                <Table className="min-w-[700px]">
                  <TableHeader>
                    <TableRow>
                      <TableHead className="w-20">Version</TableHead>
                      <TableHead className="w-24">Size</TableHead>
                      <TableHead className="w-20">Author</TableHead>
                      <TableHead>Device</TableHead>
                      <TableHead className="w-40">Created</TableHead>
                      <TableHead>Comment</TableHead>
                      <TableHead className="w-52 text-right">
                        <span className="sr-only">Version actions</span>
                      </TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {(versionsQuery.data ?? []).map((v: VersionEntry) => (
                      <TableRow key={v.version}>
                        <TableCell className="font-mono text-xs font-medium">v{v.version}</TableCell>
                        <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                          {fmtSize(v.file_size)}
                        </TableCell>
                        <TableCell
                          className="font-mono text-[11px] text-muted-foreground"
                          title={v.author_user_id}
                        >
                          {shortId(v.author_user_id)}
                        </TableCell>
                        <TableCell className="whitespace-nowrap font-mono text-[11px] text-muted-foreground">
                          {v.device_id || '—'}
                        </TableCell>
                        <TableCell className="whitespace-nowrap text-xs text-muted-foreground">
                          {fmtTime(v.created_at)}
                        </TableCell>
                        <TableCell className="max-w-[11rem] truncate text-xs text-muted-foreground" title={v.comment}>
                          {v.comment || '—'}
                        </TableCell>
                        <TableCell className="text-right">
                          <div className="flex justify-end gap-1.5">
                            <Button
                              variant="outline"
                              size="sm"
                              onClick={() => {
                                setCheckpointVersion(v.version)
                                setCheckpointName(`Checkpoint v${v.version}`)
                                setCheckpointNote('')
                              }}
                            >
                              Checkpoint
                            </Button>
                            <Button
                              variant="outline"
                              size="sm"
                              onClick={() => downloadFile(previewVault, historyFile!.rel_path, v.version)}
                              aria-label={`Download v${v.version}`}
                            >
                              <Icon name="download" className="h-3.5 w-3.5" />
                              Download
                            </Button>
                          </div>
                        </TableCell>
                      </TableRow>
                    ))}
                    {(versionsQuery.data ?? []).length === 0 && (
                      <TableRow className="hover:bg-transparent">
                        <TableCell colSpan={7} className="py-8 text-center text-sm text-muted-foreground">
                          No versions recorded.
                        </TableCell>
                      </TableRow>
                    )}
                  </TableBody>
                </Table>
              </div>
            )}
            <section className="mt-5 rounded-lg border border-border/70 bg-surface/30 p-4">
              <div className="mb-3 flex items-center justify-between gap-3">
                <div>
                  <h3 className="text-sm font-semibold">Named checkpoints</h3>
                  <p className="mt-0.5 text-xs text-muted-foreground">Pinned checkpoints stay protected from future history cleanup.</p>
                </div>
                <span className="text-xs text-muted-foreground">{checkpointsQuery.data?.length ?? 0}</span>
              </div>
              {checkpointsQuery.isLoading ? (
                <Skeleton className="h-9 w-full" />
              ) : checkpointsQuery.error ? (
                <div className="text-xs text-red-300">{(checkpointsQuery.error as Error).message}</div>
              ) : (checkpointsQuery.data ?? []).length === 0 ? (
                <div className="text-xs text-muted-foreground">No named checkpoints for this file.</div>
              ) : (
                <div className="space-y-2">
                  {(checkpointsQuery.data ?? []).map((checkpoint) => (
                    <div key={checkpoint.id} className="flex items-center gap-3 rounded-md border border-border/60 bg-background/40 px-3 py-2">
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2 text-xs font-medium">
                          <span className="truncate">{checkpoint.name}</span>
                          <span className="shrink-0 font-mono text-muted-foreground">v{checkpoint.version}</span>
                          {checkpoint.is_pinned && <Badge variant="secondary">Pinned</Badge>}
                        </div>
                        <div className="truncate text-[11px] text-muted-foreground" title={checkpoint.note}>
                          {checkpoint.note || `Created ${fmtTime(checkpoint.created_at)}`}
                        </div>
                      </div>
                      <Button variant="outline" size="sm" onClick={() => updateCheckpointPin(checkpoint)}>
                        {checkpoint.is_pinned ? 'Unpin' : 'Pin'}
                      </Button>
                      {!checkpoint.is_pinned && (
                        <Button variant="ghost" size="sm" onClick={() => removeCheckpoint(checkpoint)}>
                          Remove
                        </Button>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </section>
          </ScrollArea>
          <DialogFooter className="pt-4">
            <Button variant="outline" onClick={() => setHistoryFile(null)}>
              Close
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <Dialog open={checkpointVersion !== null} onOpenChange={(open) => !open && setCheckpointVersion(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Save named checkpoint</DialogTitle>
            <DialogDescription>
              This names the exact immutable version {checkpointVersion == null ? '' : `v${checkpointVersion}`} of {historyFile?.rel_path}.
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3 px-6">
            <label className="block space-y-1.5 text-sm">
              <span className="text-muted-foreground">Name</span>
              <Input maxLength={120} value={checkpointName} onChange={(e) => setCheckpointName(e.target.value)} autoFocus />
            </label>
            <label className="block space-y-1.5 text-sm">
              <span className="text-muted-foreground">Note (optional)</span>
              <Input maxLength={2000} value={checkpointNote} onChange={(e) => setCheckpointNote(e.target.value)} />
            </label>
          </div>
          <DialogFooter className="pt-4">
            <Button variant="outline" onClick={() => setCheckpointVersion(null)}>Cancel</Button>
            <Button disabled={!checkpointName.trim()} onClick={createCheckpoint}>Save checkpoint</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
