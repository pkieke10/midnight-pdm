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
  id: number
  username: string
  role: string
}

export interface Vault {
  id: number
  name: string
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
  author_user_id: number
  device_id: string
  comment: string
  created_at: number
}

export interface LockEntry {
  path: string
  owner_user: string
  owner_device: string
  expires_at: number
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
    let msg = `${res.status} ${res.statusText}`
    try {
      const data = await res.json()
      if (data && typeof data === 'object' && 'error' in data) msg = String((data as { error: unknown }).error)
      else if (data && typeof data === 'object' && 'message' in data) msg = String((data as { message: unknown }).message)
    } catch {
      /* ignore */
    }
    throw new ApiError(res.status, msg)
  }
  const ct = res.headers.get('content-type') || ''
  if (ct.includes('application/json')) return (await res.json()) as T
  return (await res.text()) as unknown as T
}

export const api = {
  login: (body: { username: string; password?: string; token?: string }) =>
    request<{ user_id: number; username: string; role: string; token?: string }>('/auth/login', {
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
  listUsers: () => request<User[]>('/admin/users'),
  createUser: (body: { username: string; password?: string; role: string }) =>
    request<User & { token: string }>('/admin/users', {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  listFiles: (vaultId: number, includeDeleted: boolean) =>
    request<FileEntry[]>(`/files?vault_id=${vaultId}&include_deleted=${includeDeleted}`),
  listVersions: (vaultId: number, path: string) =>
    request<VersionEntry[]>(`/versions?vault_id=${vaultId}&path=${encodeURIComponent(path)}`),
  listLocks: (vaultId: number) => request<LockEntry[]>(`/locks?vault_id=${vaultId}`),
  forceUnlock: (vaultId: number, path: string, reason: string) =>
    request<{ ok?: boolean }>('/locks/force', {
      method: 'POST',
      body: JSON.stringify({ vault_id: vaultId, path, reason }),
    }),
  downloadUrl: (vaultId: number, path: string, version?: number) =>
    `${API_BASE}/files/download?vault_id=${vaultId}&path=${encodeURIComponent(path)}` +
    (version !== undefined ? `&version=${version}` : ''),
  previewUrl: (vaultId: number, path: string, version?: number) =>
    `${API_BASE}/files/preview?vault_id=${vaultId}&path=${encodeURIComponent(path)}` +
    (version !== undefined ? `&version=${version}` : ''),
  streamUrl: (vaultId: number) =>
    `${API_BASE}/changes/stream?vault_id=${vaultId}&token=${encodeURIComponent(getToken() || '')}`,
  getUpdateLatest: () =>
    request<{
      tag: string
      url: string
      published_at: string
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
