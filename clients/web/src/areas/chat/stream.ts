import type { ChatStreamEvent, ChatTextEvent, ChatDeltaEvent } from '@/realtime/topics'

export type StreamFrame =
  | { kind: 'start'; event: ChatStreamEvent }
  | { kind: 'text_start' | 'text_end'; event: ChatTextEvent }
  | { kind: 'delta'; event: ChatDeltaEvent }
  | { kind: 'end' | 'failed'; event: ChatStreamEvent }

export interface StreamText {
  id: string
  runId: string
  channelId: string
  agentId: string
  text: string
  streaming: boolean
  createdAt: string
}

/** One transient response per run. A retry or a durable result supersedes it. */
export function reduceStream(view: ReadonlyMap<string, StreamText>, frame: StreamFrame, now: string): Map<string, StreamText> {
  const { event, kind } = frame
  const next = new Map(view)
  const current = next.get(event.run_id)

  if (kind === 'start') {
    // A provider can start again after a transport or queue retry. The new
    // invocation owns the preview and replaces the previous partial response.
    next.delete(event.run_id)
    return next
  }

  if (kind === 'end' || kind === 'text_end') {
    if (current) next.set(event.run_id, { ...current, streaming: false })
    return next
  }

  const item: StreamText = current ? { ...current } : {
    id: `stream-${event.run_id}`,
    runId: event.run_id,
    channelId: event.channel_id,
    agentId: event.agent_id,
    text: '',
    streaming: true,
    createdAt: now,
  }

  if (kind === 'failed') {
    item.text = 'The response stream failed.'
    item.streaming = false
  } else {
    item.text += kind === 'delta' ? frame.event.delta : ''
    item.streaming = true
  }
  next.set(event.run_id, { ...item })
  return next
}
