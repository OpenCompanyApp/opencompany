import { afterEach, expect, it, vi } from 'vitest'
import serverExamples from '../../../../../../tests/conformance/stream/examples/server.json'
import { createEphemeralLane } from './ephemeral'
import { parseFrame, type Update } from './wire'

function frame(kind: Update['kind']) {
    const match = serverExamples.map(example => parseFrame(JSON.stringify(example)).frame)
        .find(example => example.type === 'ephemeral' && example.update.kind === kind)!
    if (match.type !== 'ephemeral') throw new Error('Expected an ephemeral fixture.')
    return match
}

afterEach(() => vi.useRealTimers())

it('expires typing and discards stale updates without rearming the typing timer', () => {
    vi.useFakeTimers()
    const receive = vi.fn()
    const lane = createEphemeralLane({ name: 'chat.typing', channel_id: 'general' }, receive, new Set(), vi.fn())
    const typing = frame('typing')
    lane.apply(typing)
    vi.advanceTimersByTime(5_999)
    lane.apply(typing)
    expect(receive).toHaveBeenCalledExactlyOnceWith({ userId: 'user-9', userName: 'Rina', isTyping: true })
    vi.advanceTimersByTime(1)
    expect(receive).toHaveBeenLastCalledWith({ userId: 'user-9', userName: 'Rina', isTyping: false })
})

it('abandons a preview on a gap and ignores previews for a completed run', () => {
    const receive = vi.fn()
    const terminal = new Set<string>()
    const lane = createEphemeralLane({ name: 'chat.reply.stream', channel_id: 'general' }, receive, terminal, vi.fn())
    lane.apply(frame('text_delta'))
    expect(receive).not.toHaveBeenCalled()
    const start = frame('stream_start')
    lane.apply({ ...start, stream_id: 'retry' })
    lane.apply({ ...frame('text_delta'), stream_id: 'retry' })
    lane.apply({ ...frame('stream_end'), stream_id: 'retry' })
    expect(receive.mock.calls.map(([event]) => event.kind)).toEqual(['stream_start', 'stream_failed'])
    terminal.add('run-4')
    lane.apply({ ...start, stream_id: 'late' })
    expect(receive).toHaveBeenCalledTimes(2)
})
