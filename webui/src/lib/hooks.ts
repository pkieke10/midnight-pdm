import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect } from 'react'
import { api, type Vault } from './api'

export function useVaults() {
  return useQuery<Vault[]>({ queryKey: ['vaults'], queryFn: api.listVaults })
}

/** Subscribe to SSE change stream for a vault; invalidates relevant queries on "changed". */
export function useChangeStream(vaultId: number | null) {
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
