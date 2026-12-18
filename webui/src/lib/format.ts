export function fmtTime(unix: number) {
  if (!unix) return '—'
  const d = new Date(unix * 1000)
  if (Number.isNaN(d.getTime())) return '—'
  return new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  }).format(d)
}

export function fmtDate(unix: number) {
  if (!unix) return '—'
  const d = new Date(unix * 1000)
  if (Number.isNaN(d.getTime())) return '—'
  return new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
  }).format(d)
}

export function fmtSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MiB`
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GiB`
}

/** Compact display form for UUID identifiers (keep the full value in title/copy). */
export function shortId(id: string) {
  return id.length > 12 ? id.slice(0, 8) : id
}

/** Split a vault path into a directory prefix and file name for dense tables. */
export function splitPath(path: string) {
  const i = path.lastIndexOf('/')
  if (i === -1) return { dir: '', name: path }
  return { dir: path.slice(0, i + 1), name: path.slice(i + 1) }
}
