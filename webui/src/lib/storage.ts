export interface Filesystem {
  path: string
  capacity_bytes: number
  available_bytes: number
  used_percent: number
  level: 'normal' | 'warning' | 'critical'
}

export interface StorageOverview {
  refreshed_at: number
  primary_filesystems: Filesystem[]
  backup_filesystem: Filesystem | null
  separate_backup_filesystem: boolean | null
  primary_bytes: number
  backup_repository_bytes: number | null
  database_bytes: number
  manifest_bytes: number
  physical_chunk_bytes: number
  current_logical_bytes: number
  retained_revision_logical_bytes: number
  compression_savings_bytes: number
  deduplication_savings_bytes: number
  unique_chunks: number
  file_count: number
  revision_count: number
  vault_count: number
  reconciliation: {
    indexed_chunk_bytes: number
    indexed_chunks: number
    orphan_chunks: number
    orphan_chunk_bytes: number
    missing_chunks: number
    mismatched_chunks: number
    missing_manifests: number
    orphan_manifests: number
    invalid_current_manifests: number
    unindexed_vault_links: number
    other_object_bytes: number
    temporary_bytes: number
  }
  warnings: string[]
}

export interface VaultStorage {
  vault_id: string
  name: string
  file_count: number
  revision_count: number
  current_logical_bytes: number
  referenced_chunk_bytes: number
  history_chunk_bytes: number
  last_modified_at: number | null
}

export interface StorageResponse<T> {
  refreshing: boolean
  refreshed_at?: number
  error?: string
  data: T | null
}

interface Snapshot {
  id: string
  completed_at: number
  duration_ms: number
  copied_bytes: number
  reused_bytes: number
  database_bytes: number
}

export interface SnapshotEntry {
  id: string
  created_at: number
  snapshot: Snapshot | null
  verification: { at: number; error: string | null } | null
  error: string | null
}

export interface Operation {
  id: string
  action: 'create' | 'verify' | 'gc_dry_run'
  snapshot_id: string | null
  started_at: number
  finished_at: number | null
  error: string | null
  result: { unreferenced_objects?: number; grace_objects?: number; eligible_objects?: number; eligible_bytes?: number } | null
}

export interface Backups {
  enabled: boolean
  destination: string | null
  health: 'unconfigured' | 'attention' | 'available' | 'legacy_verified' | 'awaiting_backup'
  next_scheduled_at: number | null
  retention_limit: number
  retained_snapshots: number
  last_success: Snapshot | null
  last_backup_error: string | null
  refreshing: boolean
  inventory: {
    refreshed_at: number
    repository_bytes: number | null
    incremental_savings_bytes: number | null
    filesystem: Filesystem | null
    error: string | null
    snapshots: SnapshotEntry[]
  } | null
  operation: Operation | null
  last_operation: Operation | null
}
