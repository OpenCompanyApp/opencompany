import { describe, expect, it } from 'vitest'
import { reduceStream, type StreamText } from './stream'

const now = '2026-12-02T00:00:00Z'
const event = { id: 'one', run_id: 'run', invocation_id: 'invoke', channel_id: 'channel', agent_id: 'agent', message_id: 'part' }

describe('chat stream preview', () => {
  it('accumulates deltas immutably and leaves the text visible after completion', () => {
    const start = reduceStream(new Map(), { kind: 'text_start', event }, now)
    const first = reduceStream(start, { kind: 'delta', event: { ...event, delta: 'Hello' } }, now)
    const second = reduceStream(first, { kind: 'delta', event: { ...event, delta: ', world' } }, now)
    expect(first.get('run')?.text).toBe('Hello')
    const done = reduceStream(second, { kind: 'end', event }, now)
    expect(done.get('run')).toMatchObject({ text: 'Hello, world', streaming: false, channelId: 'channel' })
    expect(second.get('run')?.streaming).toBe(true)
  })

  it('clears partial text on retry and never creates an extra message for a terminal frame', () => {
    const empty = new Map<string, StreamText>()
    expect(reduceStream(empty, { kind: 'end', event }, now).size).toBe(0)
    const failed = reduceStream(empty, { kind: 'failed', event }, now)
    expect(failed.get('run')).toMatchObject({ streaming: false, text: 'The response stream failed.' })
    expect(reduceStream(failed, { kind: 'start', event }, now).size).toBe(0)
  })
})
