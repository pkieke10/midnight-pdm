import { useMemo, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, fetchBlob, fetchText, type FileEntry, type VersionEntry } from '../lib/api'
import { useVaults, useChangeStream } from '../lib/hooks'
import { Button } from '../components/ui/button'
import { Input } from '../components/ui/input'
import { Badge } from '../components/ui/badge'
import { Card, CardContent } from '../components/ui/card'
import { Skeleton } from '../components/ui/skeleton'
import { Select } from '../components/ui/select'
import { Label } from '../components/ui/label'
import { ScrollArea } from '../components/ui/scroll-area'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '../components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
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

type SortKey = 'rel_path' | 'latest_version' | 'updated_at'

function fmtTime(unix: number) {
  if (!unix) return '—'
  return new Date(unix * 1000).toLocaleString()
}

function fmtSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`
}

async function downloadFile(vaultId: number, path: string, version?: number) {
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
    toast.success('Download started')
  } catch (e) {
    toast.error(`Download failed: ${(e as Error).message}`)
  }
}

export default function FilesPage() {
  const { data: vaults } = useVaults()
  const [vaultId, setVaultId] = useState<number | null>(null)
  const [includeDeleted, setIncludeDeleted] = useState(false)
  const [search, setSearch] = useState('')
  const [sortKey, setSortKey] = useState<SortKey>('rel_path')
  const [sortDir, setSortDir] = useState<1 | -1>(1)

  const [previewFile, setPreviewFile] = useState<FileEntry | null>(null)
  const [previewText, setPreviewText] = useState<string | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [historyFile, setHistoryFile] = useState<FileEntry | null>(null)

  const effectiveVault = vaultId ?? vaults?.[0]?.id ?? null
  useChangeStream(effectiveVault)

  const filesQuery = useQuery({
    queryKey: ['files', effectiveVault, includeDeleted],
    queryFn: () => api.listFiles(effectiveVault as number, includeDeleted),
    enabled: effectiveVault != null,
  })

  const versionsQuery = useQuery({
    queryKey: ['versions', effectiveVault, historyFile?.rel_path],
    queryFn: () => api.listVersions(effectiveVault as number, historyFile!.rel_path),
    enabled: effectiveVault != null && historyFile != null,
  })

  const openPreview = async (f: FileEntry) => {
    setPreviewFile(f)
    setPreviewText(null)
    setPreviewError(null)
    try {
      const res = await fetchText(api.previewUrl(effectiveVault as number, f.rel_path))
      if (res.ok) setPreviewText(res.text)
      else if (res.status === 415) setPreviewError('Binary or too-large file — preview not available (max 1 MiB text).')
      else setPreviewError(`Preview failed: HTTP ${res.status}`)
    } catch (e) {
      setPreviewError(`Preview failed: ${(e as Error).message}`)
    }
  }

  const rows = useMemo(() => {
    let list = filesQuery.data ?? []
    const q = search.trim().toLowerCase()
    if (q) list = list.filter((f) => f.rel_path.toLowerCase().includes(q))
    const sorted = [...list].sort((a, b) => {
      let cmp = 0
      if (sortKey === 'rel_path') cmp = a.rel_path.localeCompare(b.rel_path)
      else cmp = (a[sortKey] as number) - (b[sortKey] as number)
      return cmp * sortDir
    })
    return sorted
  }, [filesQuery.data, search, sortKey, sortDir])

  const toggleSort = (key: SortKey) => {
    if (sortKey === key) setSortDir((d) => (d === 1 ? -1 : 1))
    else {
      setSortKey(key)
      setSortDir(1)
    }
  }

  const sortIndicator = (key: SortKey) => (sortKey === key ? (sortDir === 1 ? ' ▲' : ' ▼') : '')

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-3">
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
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={includeDeleted}
            onChange={(e) => setIncludeDeleted(e.target.checked)}
            className="h-4 w-4 accent-primary"
          />
          Include deleted
        </label>
        <div className="w-72">
          <Input placeholder="Search paths…" value={search} onChange={(e) => setSearch(e.target.value)} />
        </div>
        <span className="ml-auto text-sm text-muted-foreground">{rows.length} file(s)</span>
      </div>

      <Card>
        {filesQuery.isLoading ? (
          <CardContent className="space-y-3 p-6">
            {[...Array(6)].map((_, i) => (
              <Skeleton key={i} className="h-8 w-full" />
            ))}
          </CardContent>
        ) : filesQuery.error ? (
          <CardContent className="p-6 text-destructive">{(filesQuery.error as Error).message}</CardContent>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead className="cursor-pointer select-none" onClick={() => toggleSort('rel_path')}>
                  Path{sortIndicator('rel_path')}
                </TableHead>
                <TableHead className="cursor-pointer select-none" onClick={() => toggleSort('latest_version')}>
                  Version{sortIndicator('latest_version')}
                </TableHead>
                <TableHead className="cursor-pointer select-none" onClick={() => toggleSort('updated_at')}>
                  Updated{sortIndicator('updated_at')}
                </TableHead>
                <TableHead>Status</TableHead>
                <TableHead className="w-10" />
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.length === 0 && (
                <TableRow>
                  <TableCell colSpan={5} className="text-center text-muted-foreground">
                    No files found.
                  </TableCell>
                </TableRow>
              )}
              {rows.map((f) => (
                <TableRow key={f.rel_path}>
                  <TableCell className="font-mono text-xs">{f.rel_path}</TableCell>
                  <TableCell>v{f.latest_version}</TableCell>
                  <TableCell className="text-muted-foreground">{fmtTime(f.updated_at)}</TableCell>
                  <TableCell>
                    {f.is_deleted ? (
                      <Badge variant="destructive">deleted</Badge>
                    ) : (
                      <Badge variant="success">active</Badge>
                    )}
                  </TableCell>
                  <TableCell className="text-right">
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button variant="ghost" size="sm">
                          ⋯
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent>
                        <DropdownMenuItem onClick={() => downloadFile(effectiveVault as number, f.rel_path)}>
                          Download (latest)
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => openPreview(f)}>Preview</DropdownMenuItem>
                        <DropdownMenuItem onClick={() => setHistoryFile(f)}>History</DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      </Card>

      {/* Preview dialog */}
      <Dialog open={previewFile !== null} onOpenChange={(o) => !o && setPreviewFile(null)}>
        <DialogContent className="max-w-3xl">
          <DialogHeader>
            <DialogTitle className="font-mono text-sm">{previewFile?.rel_path}</DialogTitle>
            <DialogDescription>Text preview (latest version)</DialogDescription>
          </DialogHeader>
          <ScrollArea className="max-h-[60vh] px-6 pb-4">
            {previewText !== null ? (
              <pre className="whitespace-pre-wrap break-all rounded-md bg-muted/50 p-3 text-xs">{previewText}</pre>
            ) : previewError ? (
              <p className="text-sm text-muted-foreground">{previewError}</p>
            ) : (
              <div className="space-y-2">
                <Skeleton className="h-4 w-full" />
                <Skeleton className="h-4 w-5/6" />
                <Skeleton className="h-4 w-4/6" />
              </div>
            )}
          </ScrollArea>
        </DialogContent>
      </Dialog>

      {/* History dialog */}
      <Dialog open={historyFile !== null} onOpenChange={(o) => !o && setHistoryFile(null)}>
        <DialogContent className="max-w-3xl">
          <DialogHeader>
            <DialogTitle className="font-mono text-sm">Version history — {historyFile?.rel_path}</DialogTitle>
          </DialogHeader>
          <ScrollArea className="max-h-[60vh] px-6 pb-4">
            {versionsQuery.isLoading ? (
              <div className="space-y-2">
                <Skeleton className="h-8 w-full" />
                <Skeleton className="h-8 w-full" />
              </div>
            ) : versionsQuery.error ? (
              <p className="text-sm text-destructive">{(versionsQuery.error as Error).message}</p>
            ) : (
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>Ver</TableHead>
                    <TableHead>Size</TableHead>
                    <TableHead>Author</TableHead>
                    <TableHead>Device</TableHead>
                    <TableHead>Created</TableHead>
                    <TableHead>Comment</TableHead>
                    <TableHead className="w-24" />
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {(versionsQuery.data ?? []).map((v: VersionEntry) => (
                    <TableRow key={v.version}>
                      <TableCell>v{v.version}</TableCell>
                      <TableCell>{fmtSize(v.file_size)}</TableCell>
                      <TableCell>#{v.author_user_id}</TableCell>
                      <TableCell className="font-mono text-xs">{v.device_id}</TableCell>
                      <TableCell className="text-muted-foreground">{fmtTime(v.created_at)}</TableCell>
                      <TableCell className="max-w-[10rem] truncate text-muted-foreground" title={v.comment}>
                        {v.comment || '—'}
                      </TableCell>
                      <TableCell>
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => downloadFile(effectiveVault as number, historyFile!.rel_path, v.version)}
                        >
                          Download
                        </Button>
                      </TableCell>
                    </TableRow>
                  ))}
                  {(versionsQuery.data ?? []).length === 0 && (
                    <TableRow>
                      <TableCell colSpan={7} className="text-center text-muted-foreground">
                        No versions.
                      </TableCell>
                    </TableRow>
                  )}
                </TableBody>
              </Table>
            )}
          </ScrollArea>
        </DialogContent>
      </Dialog>
    </div>
  )
}
