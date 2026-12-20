import { useId, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type User, type VaultGrant } from '../lib/api'
import { Button } from '../components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '../components/ui/dialog'
import { Label } from '../components/ui/label'
import { Select } from '../components/ui/select'

type VaultRole = VaultGrant['role'] | 'none'
type AccountRole = 'member' | 'readonly'

export function UserPermissions({ user, onClose }: { user: User; onClose: () => void }) {
  const id = useId()
  const queryClient = useQueryClient()
  const grantsKey = ['vault-grants', user.id]
  const vaults = useQuery({ queryKey: ['vaults'], queryFn: api.listVaults })
  const grants = useQuery({ queryKey: grantsKey, queryFn: () => api.listVaultGrants(user.id) })
  const [selectedVault, setSelectedVault] = useState<string>()
  const [grantDraft, setGrantDraft] = useState<{ role: VaultRole; can_delete: boolean }>()
  const [accountDraft, setAccountDraft] = useState<AccountRole>()
  const vaultId = selectedVault ?? vaults.data?.[0]?.id ?? ''
  const currentGrant = grants.data?.find((grant) => grant.vault_id === vaultId)
  const currentRole = currentGrant?.role ?? 'none'
  const currentDelete = currentGrant?.can_delete ?? false
  const grant = grantDraft ?? { role: currentRole, can_delete: currentDelete }
  const accountRole = accountDraft ?? user.role as AccountRole

  const saveGrant = useMutation({
    mutationFn: () => {
      if (grant.role === 'none') return api.removeVaultGrant(user.id, vaultId)
      return api.setVaultGrant(user.id, vaultId, { role: grant.role, can_delete: grant.can_delete })
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: grantsKey })
      setGrantDraft(undefined)
      toast.success('Vault access updated')
    },
  })
  const saveAccount = useMutation({
    mutationFn: () => api.setAccountRole(user.id, accountRole),
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: grantsKey }),
        queryClient.invalidateQueries({ queryKey: ['users'] }),
      ])
      setAccountDraft(undefined)
      setGrantDraft(undefined)
      toast.success('Account role updated')
    },
  })

  const busy = saveGrant.isPending || saveAccount.isPending
  const error = vaults.error ?? grants.error ?? saveAccount.error ?? saveGrant.error
  const grantChanged = grant.role !== currentRole || grant.can_delete !== currentDelete

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose() }}>
      <DialogContent labelledBy={`${id}-title`}>
        <DialogHeader>
          <DialogTitle id={`${id}-title`}>Permissions for {user.username}</DialogTitle>
          <DialogDescription>Choose what this user can do in each vault.</DialogDescription>
        </DialogHeader>
        <div className="space-y-5 px-6">
          <p className="rounded-md border border-amber-400/20 bg-amber-400/5 px-3 py-2 text-xs leading-relaxed text-muted-foreground">
            Revoking access blocks future server access and sync. It cannot remove files or copies already downloaded to this user's devices.
          </p>
          <form className="space-y-2 border-b border-border pb-5" onSubmit={(event) => { event.preventDefault(); saveAccount.mutate() }}>
            <Label htmlFor={`${id}-account`}>Account role</Label>
            <Select id={`${id}-account`} value={accountRole} disabled={busy} onValueChange={(value) => setAccountDraft(value as AccountRole)}>
              <option value="member">Member</option>
              <option value="readonly">Read only</option>
            </Select>
            <p className="text-xs text-muted-foreground">Changing to Read only converts all Editor grants to Viewer and removes direct deletion.</p>
            <Button type="submit" variant="outline" disabled={busy || accountRole === user.role}>Save account role</Button>
          </form>
          {vaults.isPending || grants.isPending ? (
            <p className="text-sm text-muted-foreground" role="status">Loading vault access…</p>
          ) : !vaults.error && !grants.error && vaultId ? (
            <form className="space-y-3" onSubmit={(event) => { event.preventDefault(); saveGrant.mutate() }}>
              <div className="space-y-2">
                <Label htmlFor={`${id}-vault`}>Vault</Label>
                <Select id={`${id}-vault`} value={vaultId} disabled={busy} onValueChange={(value) => {
                  setSelectedVault(value)
                  setGrantDraft(undefined)
                  saveGrant.reset()
                }}>
                  {(vaults.data ?? []).map((vault) => <option key={vault.id} value={vault.id}>{vault.name}</option>)}
                </Select>
              </div>
              <div className="space-y-2">
                <Label htmlFor={`${id}-access`}>Vault role</Label>
                <Select id={`${id}-access`} value={grant.role} disabled={busy} onValueChange={(value) =>
                  setGrantDraft({ role: value as VaultRole, can_delete: value === 'editor' && grant.can_delete })
                }>
                  <option value="none">No access</option>
                  <option value="viewer">Viewer</option>
                  <option value="editor" disabled={user.role === 'readonly'}>Editor</option>
                </Select>
                <p className="text-xs text-muted-foreground">Viewers can browse and sync down. Editors can also lock and commit files.</p>
              </div>
              {grant.role === 'editor' && (
                <label className="flex items-center gap-2 text-sm">
                  <input type="checkbox" className="accent-brand" checked={grant.can_delete} disabled={busy}
                    onChange={(event) => setGrantDraft({ ...grant, can_delete: event.target.checked })} />
                  Allow direct deletion
                </label>
              )}
              <Button type="submit" disabled={busy || !grantChanged}>Save vault access</Button>
            </form>
          ) : !error && <p className="text-sm text-muted-foreground">Create a vault before assigning access.</p>}
          {error && <p role="alert" className="break-words text-sm text-red-300">{error.message}</p>}
        </div>
        <DialogFooter className="pt-4">
          <Button variant="outline" disabled={busy} onClick={onClose}>Close</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
