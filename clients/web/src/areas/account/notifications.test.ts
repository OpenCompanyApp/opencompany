import { describe, expect, it, vi } from 'vitest'
import { topics } from '@/realtime/topics'
import { projectTopicPayload, wireTopic } from '@/realtime/transports/stream/topics'

describe('notification topic', () => {
  it('addresses Reverb by recipient and relies on the Stream connection recipient', () => {
    expect(topics['notification.created'].channel({ userId: 'user-id' })).toBe('notifications.user-id')
    expect(topics['notification.created'].event).toBe('.notification.created')
    expect(wireTopic('notification.created', { userId: 'user-id' })).toEqual({ name: 'notification.created' })
  })

  it('projects a Stream resource and refreshes for reference-only envelopes', () => {
    const receive = vi.fn()
    const refresh = vi.fn()
    const notification = { id: 'notice-1', workspace_id: 'workspace-1' }
    projectTopicPayload('notification.created', {}, '.notification.created', { payload: { notification } }, receive, refresh)
    expect(receive).toHaveBeenCalledWith({ notification })
    projectTopicPayload('notification.created', {}, '.notification.created', { subject: 'notice-2' }, receive, refresh)
    expect(refresh).toHaveBeenCalledOnce()
  })
})
