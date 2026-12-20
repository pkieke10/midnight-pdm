import type { Backups, Operation, StorageOverview, StorageResponse, VaultStorage } from './storage'

const API_BASE = '/api/v1'

export class ApiError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

export function getToken(): string | null {
  return localStorage.getItem('pdm_token')
}

export function setToken(token: string | null) {
  if (token) localStorage.setItem('pdm_token', token)
  else localStorage.removeItem('pdm_token')
}

export interface User {
  id: string
  username: string
  role: string
}

export interface Vault {
  id: string
  name: string
}

export interface VaultGrant {
  vault_id: string
  role: 'viewer' | 'editor'
  can_delete: boolean
}

export interface FileEntry {
  rel_path: string
  latest_version: number
  latest_manifest: string
  is_deleted: boolean
  updated_at: number
}

export interface VersionEntry {
  version: number
  manifest_hash: string
  file_size: number
  file_hash: string
  author_user_id: string
  device_id: string
  comment: string
  created_at: number
}

export interface CheckpointEntry {
  id: string
  vault_id: string
  rel_path: string
  version: number
  name: string
  note: string
  created_by: string
  created_at: number
  is_pinned: boolean
}

export interface LockEntry {
  path: string
  owner_user: string
  owner_device: string
  expires_at: number
}

export interface DeletionRequest {
  id: string
  rel_path: string
  version: number
  requested_by: string
  created_at: number
  status: 'pending' | 'approved' | 'rejected'
  reason?: string | null
}

async function request<T>(path: string, options: RequestInit = {}): Promise<T> {
  const token = getToken()
  const headers: Record<string, string> = {
    ...(options.headers as Record<string, string> | undefined),
  }
  if (token) headers['Authorization'] = `Bearer ${token}`
  if (options.body && !headers['Content-Type']) headers['Content-Type'] = 'application/json'

  const res = await fetch(`${API_BASE}${path}`, { ...options, headers })
  if (!res.ok) {
    const text = (await res.text()).trim()
    let msg = text || `${res.status} ${res.statusText}`
    if (text.startsWith('{')) {
      try {
        const data = JSON.parse(text) as { error?: unknown; message?: unknown }
        if (data.error != null) msg = String(data.error)
        else if (data.message != null) msg = String(data.message)
      } catch {
        /* keep raw text */
      }
    }
    throw new ApiError(res.status, msg)
  }
  if (res.status === 204) return undefined as T
  const ct = res.headers.get('content-type') || ''
  if (ct.includes('application/json')) return (await res.json()) as T
  return (await res.text()) as unknown as T
}

export const api = {
  login: (body: { username: string; password?: string; token?: string }) =>
    request<{ user_id: string; username: string; role: string; token?: string }>('/auth/login', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  setPassword: (password: string) =>
    request<{ ok?: boolean }>('/auth/set_password', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  createSession: (ttl_days?: number) =>
    request<{ token: string; expires_in_days: number }>('/auth/session', {
      method: 'POST',
      body: JSON.stringify(ttl_days ? { ttl_days } : {}),
    }),
  listVaults: () => request<Vault[]>('/vaults'),
  createVault: (name: string) =>
    request<Vault>('/vaults', { method: 'POST', body: JSON.stringify({ name }) }),
  storage: () => request<StorageResponse<StorageOverview>>('/admin/storage'),
  vaultStorage: () => request<StorageResponse<VaultStorage[]>>('/admin/storage/vaults'),
  backups: () => request<Backups>('/admin/backups'),
  refreshStorage: () => request<void>('/admin/storage/refresh', { method: 'POST' }),
  createBackup: () => request<Operation>('/admin/backups/create', { method: 'POST' }),
  verifyBackup: (id: string) =>
    request<Operation>(`/admin/backups/${encodeURIComponent(id)}/verify`, { method: 'POST' }),
  dryRunBackupGc: () => request<Operation>('/admin/backups/gc/dry-run', { method: 'POST' }),
  listUsers: () => request<User[]>('/admin/users'),
  listVaultGrants: (userId: string) =>
    request<VaultGrant[]>(`/admin/users/${encodeURIComponent(userId)}/vaults`),
  setVaultGrant: (userId: string, vaultId: string, grant: Pick<VaultGrant, 'role' | 'can_delete'>) =>
    request<void>(`/admin/users/${encodeURIComponent(userId)}/vaults/${encodeURIComponent(vaultId)}`, {
      method: 'PUT',
      body: JSON.stringify(grant),
    }),
  removeVaultGrant: (userId: string, vaultId: string) =>
    request<void>(`/admin/users/${encodeURIComponent(userId)}/vaults/${encodeURIComponent(vaultId)}`, {
      method: 'DELETE',
    }),
  setAccountRole: (userId: string, role: 'member' | 'readonly') =>
    request<void>(`/admin/users/${encodeURIComponent(userId)}/role`, {
      method: 'PUT',
      body: JSON.stringify({ role }),
    }),
  createUser: (body: { username: string; password?: string; role: string }) =>
    request<User & { token: string }>('/admin/users', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  deleteUser: (userId: string) =>
    request<{ ok?: boolean }>('/admin/users', {
      method: 'DELETE',
      body: JSON.stringify({ username: userId }), // server identifies by username
    }),
  resetUserPassword: (userId: string, password: string) =>
    request<{ ok?: boolean }>('/admin/users/password', {
      method: 'POST',
      body: JSON.stringify({ username: userId, password }),
    }),
  listFiles: (vaultId: string, includeDeleted: boolean) =>
    request<FileEntry[]>(
      `/files?vault_id=${encodeURIComponent(vaultId)}&include_deleted=${includeDeleted}`
    ),
  listVersions: (vaultId: string, path: string) =>
    request<VersionEntry[]>(
      `/versions?vault_id=${encodeURIComponent(vaultId)}&path=${encodeURIComponent(path)}`
    ),
  listCheckpoints: (vaultId: string, path: string) =>
    request<CheckpointEntry[]>(
      `/checkpoints?vault_id=${encodeURIComponent(vaultId)}&path=${encodeURIComponent(path)}`
    ),
  createCheckpoint: (body: { vault_id: string; path: string; version: number; name: string; note: string }) =>
    request<CheckpointEntry>('/checkpoints', { method: 'POST', body: JSON.stringify(body) }),
  setCheckpointPinned: (id: string, vaultId: string, pinned: boolean) =>
    request<void>(`/checkpoints/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify({ vault_id: vaultId, pinned }),
    }),
  deleteCheckpoint: (id: string, vaultId: string) =>
    request<void>(`/checkpoints/${encodeURIComponent(id)}?vault_id=${encodeURIComponent(vaultId)}`, {
      method: 'DELETE',
    }),
  listDeletionRequests: (vaultId: string) =>
    request<DeletionRequest[]>(`/files/deletion-requests?vault_id=${encodeURIComponent(vaultId)}`),
  requestDeletion: (vaultId: string, path: string, reason: string) =>
    request<DeletionRequest>('/files/deletion-requests', {
      method: 'POST',
      body: JSON.stringify({ vault_id: vaultId, path, reason }),
    }),
  reviewDeletion: (id: string, approve: boolean) =>
    request<void>(`/files/deletion-requests/${encodeURIComponent(id)}`, {
      method: 'POST',
      body: JSON.stringify({ approve }),
    }),
  listLocks: (vaultId: string) =>
    request<LockEntry[]>(`/locks?vault_id=${encodeURIComponent(vaultId)}`),
  forceUnlock: (vaultId: string, path: string, reason: string) =>
    request<{ ok?: boolean }>('/locks/force', {
      method: 'POST',
      body: JSON.stringify({ vault_id: vaultId, path, reason }),
    }),
  downloadUrl: (vaultId: string, path: string, version?: number) =>
    `${API_BASE}/files/download?vault_id=${encodeURIComponent(vaultId)}&path=${encodeURIComponent(path)}` +
    (version !== undefined ? `&version=${version}` : ''),
  previewUrl: (vaultId: string, path: string, version?: number) =>
    `${API_BASE}/files/preview?vault_id=${encodeURIComponent(vaultId)}&path=${encodeURIComponent(path)}` +
    (version !== undefined ? `&version=${version}` : ''),
  streamUrl: (vaultId: string) =>
    `${API_BASE}/changes/stream?vault_id=${encodeURIComponent(vaultId)}&token=${encodeURIComponent(getToken() || '')}`, 
  getUpdateLatest: () =>
    request<{
      tag: string
      url: string
      published_at: string
      current_version: string
      assets: { name: string; browser_download_url: string; size: number }[]
    }>('/update/latest'),
}

export async function fetchBlob(path: string): Promise<Blob> {
  const token = getToken()
  const res = await fetch(path, {
    headers: token ? { Authorization: `Bearer ${token}` } : {},
  })
  if (!res.ok) throw new ApiError(res.status, `${res.status} ${res.statusText}`)
  return res.blob()
}

export async function fetchText(path: string): Promise<{ ok: boolean; status: number; text: string }> {
  const token = getToken()
  const res = await fetch(path, {
    headers: token ? { Authorization: `Bearer ${token}` } : {},
  })
  const text = await res.text()
  return { ok: res.ok, status: res.status, text }
}
