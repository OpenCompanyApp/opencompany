import { describe, expect, it, vi } from 'vitest'
import { projectTopicPayload, wireTopic } from '@/realtime/transports/stream/topics'

describe('notification topic', () => {
  it('relies on the stream connection recipient rather than a per-user selector', () => {
    expect(wireTopic('notification.created', { userId: 'user-id' })).toEqual({ name: 'notification.created' })
  })

  it('projects a Stream resource and refreshes for reference-only envelopes', () => {
    const receive = vi.fn()
    const refresh = vi.fn()
    const notification = { id: 'notice-1', workspace_id: 'workspace-1' }
    projectTopicPayload('notification.created', {}, { payload: { notification } }, receive, refresh)
    expect(receive).toHaveBeenCalledWith({ notification })
    projectTopicPayload('notification.created', {}, { subject: 'notice-2' }, receive, refresh)
    expect(refresh).toHaveBeenCalledOnce()
  })
})
