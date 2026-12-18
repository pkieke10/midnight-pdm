import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { api, type Vault } from './api'

const VAULT_KEY = 'pdm_selected_vault'

export function useVaults() {
  return useQuery<Vault[]>({ queryKey: ['vaults'], queryFn: api.listVaults })
}

/**
 * Vaults plus a remembered selection that survives page switches and reloads.
 * Falls back to the first vault whenever the stored id no longer exists.
 */
export function useVaultSelection() {
  const { data: vaults, ...query } = useVaults()
  const [storedId, setStoredId] = useState<string | null>(() => localStorage.getItem(VAULT_KEY))

  const vaultId = useMemo(() => {
    const list = vaults ?? []
    if (list.length === 0) return null
    const remembered = storedId ? list.find((v) => v.id === storedId) : undefined
    const defaultVault = list.find((v) => v.name === 'main') ?? list[0]
    return (remembered ?? defaultVault).id
  }, [vaults, storedId])

  useEffect(() => {
    if (vaultId != null) localStorage.setItem(VAULT_KEY, String(vaultId))
  }, [vaultId])

  const selectVault = useCallback((id: string) => {
    setStoredId(id)
    localStorage.setItem(VAULT_KEY, id)
  }, [])

  return {
    ...query,
    vaults: vaults ?? [],
    vaultId,
    selectVault,
  }
}

/** Subscribe to SSE change stream for a vault; invalidates relevant queries on "changed". */
export function useChangeStream(vaultId: string | null) {
  const qc = useQueryClient()
  useEffect(() => {
    if (vaultId == null) return
    let es: EventSource | null = null
    try {
      es = new EventSource(api.streamUrl(vaultId))
      es.addEventListener('changed', () => {
        qc.invalidateQueries({ queryKey: ['files', vaultId] })
        qc.invalidateQueries({ queryKey: ['locks', vaultId] })
        qc.invalidateQueries({ queryKey: ['versions', vaultId] })
        qc.invalidateQueries({ queryKey: ['vaults'] })
      })
    } catch {
      /* EventSource unsupported */
    }
    return () => {
      es?.close()
    }
  }, [vaultId, qc])
}
