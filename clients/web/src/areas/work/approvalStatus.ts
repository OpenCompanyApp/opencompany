import type { Approval } from './types'

export function isApprovalOpen(status: Approval['status']) {
  return status === 'pending' || status === 'partially_approved'
}
