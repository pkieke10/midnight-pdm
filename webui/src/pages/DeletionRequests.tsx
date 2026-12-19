import { useId, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { api, type DeletionRequest } from '../lib/api'
import { fmtTime } from '../lib/format'
import { Button } from '../components/ui/button'
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from '../components/ui/dialog'

export function DeletionRequests({
  vaultId, isAdmin, requestPath, onClose,
}: {
  vaultId: string
  isAdmin: boolean
  requestPath: string | null
  onClose: () => void
}) {
  const titleId = useId()
  const [review, setReview] = useState<{ request: DeletionRequest; approve: boolean } | null>(null)
  const queryClient = useQueryClient()
  const queryKey = ['deletion-requests', vaultId]
  const requests = useQuery({
    queryKey,
    queryFn: () => api.listDeletionRequests(vaultId),
    enabled: requestPath === null,
  })
  const users = useQuery({
    queryKey: ['users'],
    queryFn: api.listUsers,
    enabled: isAdmin && requestPath === null,
  })
  const submit = useMutation({
    mutationFn: (path: string) => api.requestDeletion(vaultId, path),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey })
      toast.success('Deletion request submitted')
      onClose()
    },
  })
  const decide = useMutation({
    mutationFn: ({ request, approve }: NonNullable<typeof review>) =>
      api.reviewDeletion(request.id, approve),
    onSuccess: (_, { approve }) => {
      void queryClient.invalidateQueries({ queryKey })
      void queryClient.invalidateQueries({ queryKey: ['files', vaultId] })
      toast.success(approve ? 'Deletion approved' : 'Deletion rejected')
      setReview(null)
    },
  })

  const busy = submit.isPending || decide.isPending
  const error = submit.error ?? decide.error
  const title = requestPath !== null ? 'Request deletion'
    : review ? (review.approve ? 'Approve deletion' : 'Reject deletion')
    : 'Deletion requests'

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose() }}>
      <DialogContent labelledBy={titleId}>
        <DialogHeader>
          <DialogTitle id={titleId}>{title}</DialogTitle>
          {requestPath !== null && <DialogDescription>An administrator must approve this request before the shared file is deleted.</DialogDescription>}
          {review?.approve && <DialogDescription>Approval deletes the shared file and keeps its version history.</DialogDescription>}
        </DialogHeader>
        <div className="space-y-3 px-6">
          {requestPath !== null || review ? (
            <p className="break-all rounded-md border border-border bg-surface px-3 py-2 font-mono text-xs">
              {requestPath ?? `${review!.request.rel_path} · v${review!.request.version}`}
            </p>
          ) : requests.isPending ? (
            <p className="text-sm text-muted-foreground" role="status">Loading requests…</p>
          ) : requests.error ? (
            <div className="space-y-2">
              <p className="text-sm text-red-300" role="alert">{requests.error.message}</p>
              <Button variant="outline" size="sm" onClick={() => void requests.refetch()}>Try again</Button>
            </div>
          ) : requests.data.length === 0 ? (
            <p className="text-sm text-muted-foreground">No deletion requests.</p>
          ) : (
            <ul className="divide-y divide-border rounded-md border border-border">
              {requests.data.map((request) => (
                <li key={request.id} className="flex flex-wrap items-center justify-between gap-3 px-3 py-2.5">
                  <div className="min-w-0 flex-1">
                    <p className="break-all text-sm font-medium">{request.rel_path}</p>
                    <p className="mt-1 text-xs text-muted-foreground">
                      v{request.version} · {fmtTime(request.created_at)} · <span className="capitalize">{request.status}</span>
                    </p>
                    {isAdmin && (
                      <p className="mt-1 break-all text-xs text-muted-foreground">
                        Requested by {users.data?.find((user) => user.id === request.requested_by)?.username ?? request.requested_by}
                      </p>
                    )}
                  </div>
                  {isAdmin && request.status === 'pending' && (
                    <div className="flex flex-wrap gap-2">
                      <Button variant="outline" size="sm" onClick={() => setReview({ request, approve: false })}>Reject</Button>
                      <Button variant="outline" size="sm" onClick={() => setReview({ request, approve: true })}>Approve</Button>
                    </div>
                  )}
                </li>
              ))}
            </ul>
          )}
          {error && <p role="alert" className="break-words text-sm text-red-300">{error.message}</p>}
        </div>
        <DialogFooter className="pt-4">
          {review ? (
            <Button variant="outline" disabled={busy} onClick={() => { decide.reset(); setReview(null) }}>Back</Button>
          ) : (
            <Button variant="outline" disabled={busy} onClick={onClose}>{requestPath !== null ? 'Cancel' : 'Close'}</Button>
          )}
          {requestPath !== null && (
            <Button disabled={busy} onClick={() => submit.mutate(requestPath)}>
              {busy ? 'Submitting…' : 'Submit request'}
            </Button>
          )}
          {review && (
            <Button variant={review.approve ? 'destructive' : 'default'} disabled={busy} onClick={() => decide.mutate(review)}>
              {busy ? 'Saving…' : review.approve ? 'Approve deletion' : 'Reject request'}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
