import type { PresenceEvent, PresenceMember } from '../../topics'
import { acceptsUpdate, presenceMember } from './topics'
import type { EphemeralFrame, WireTopic } from './wire'

type Typing = { userId: string; userName: string; isTyping: boolean }
type Preview = { runId: string; agentId: string; last: number; ended: boolean }
const trackedStreams = 256

/**
 * Owns volatile state for one lane. Its state is never a resume cursor. Presence
 * publishes only a complete roster, and text deltas require an intact start.
 */
export function createEphemeralLane(
    topic: WireTopic,
    receive: (event: unknown) => void,
    terminalRuns: ReadonlySet<string>,
    resubscribe: () => void,
) {
    const sequences = new Map<string, number>()
    const previews = new Map<string, Preview>()
    const typing = new Map<string, { event: Typing; timer: ReturnType<typeof setTimeout> }>()
    let rosterStream: string | undefined
    let snapshot: Map<string, PresenceMember> | undefined
    let roster = new Map<string, PresenceMember>()
    const presence = (event: PresenceEvent) => receive(event)

    function discardPreview(streamId: string, preview: Preview) {
        previews.delete(streamId)
        receive({ kind: 'stream_reset', stream_id: streamId, run_id: preview.runId, agent_id: preview.agentId })
    }

    return {
        apply(frame: EphemeralFrame) {
            const { stream_id: streamId, seq, update } = frame
            if (!acceptsUpdate(topic.name, update.kind)) throw new Error('Ephemeral update on the wrong lane.')
            const last = sequences.get(streamId) ?? 0
            if (seq <= last) return
            sequences.delete(streamId)
            sequences.set(streamId, seq)
            // Bound history for ended streams and replacement signals. An
            // evicted reply cannot be reassembled without a new stream start.
            if (sequences.size > trackedStreams) sequences.delete(sequences.keys().next().value!)
            switch (update.kind) {
                case 'typing': {
                    const { user_id: userId, user_name: userName, is_typing: isTyping } = update
                    const previous = typing.get(userId)
                    if (previous) clearTimeout(previous.timer)
                    typing.delete(userId)
                    const event = { userId, userName, isTyping }
                    if (isTyping) {
                        typing.set(userId, { event, timer: setTimeout(() => {
                            typing.delete(userId)
                            receive({ ...event, isTyping: false })
                        }, 6000) })
                    }
                    receive(event)
                    break
                }
                case 'presence_snapshot':
                    if (seq !== last + 1 || (rosterStream !== undefined && rosterStream !== streamId)
                        || (rosterStream !== undefined && !snapshot)) return resubscribe()
                    rosterStream = streamId
                    snapshot ??= new Map()
                    for (const raw of update.members) {
                        const member = presenceMember(raw)
                        snapshot.set(member.id, member)
                    }
                    if (update.complete) {
                        roster = snapshot
                        snapshot = undefined
                        presence({ type: 'snapshot', members: [...roster.values()] })
                    }
                    break
                case 'presence_upsert':
                case 'presence_remove':
                    if (seq !== last + 1 || streamId !== rosterStream || snapshot) return resubscribe()
                    if (update.kind === 'presence_upsert') {
                        const member = presenceMember(update.member)
                        const type = roster.has(member.id) ? 'updated' : 'joined'
                        roster.set(member.id, member)
                        presence({ type, member })
                    } else if (roster.delete(update.user_id)) presence({ type: 'left', id: update.user_id })
                    break
                case 'frame_ready':
                    receive({ ...update, stream_id: streamId, seq })
                    break
                case 'stream_start':
                    if (seq === 1 && !terminalRuns.has(update.run_id)) {
                        // A newer attempt supersedes the older preview for this run.
                        for (const [id, preview] of previews) {
                            if (preview.runId === update.run_id) previews.delete(id)
                        }
                        if (previews.size >= trackedStreams) return resubscribe()
                        previews.set(streamId, { runId: update.run_id, agentId: update.agent_id, last: seq, ended: false })
                        receive({ ...update, stream_id: streamId, seq })
                    }
                    break
                default: {
                    const preview = previews.get(streamId)
                    if (!preview || preview.ended || seq <= preview.last) break
                    if (seq !== preview.last + 1 || terminalRuns.has(preview.runId)) {
                        discardPreview(streamId, preview)
                        break
                    }
                    preview.last = seq
                    preview.ended = update.kind === 'stream_end' || update.kind === 'stream_failed'
                    receive({ ...update, stream_id: streamId, run_id: preview.runId, agent_id: preview.agentId, seq })
                }
            }
        },
        finishRun(runId: string) {
            for (const [streamId, preview] of previews) {
                if (preview.runId === runId) discardPreview(streamId, preview)
            }
        },
        clear() {
            if (rosterStream !== undefined) presence({ type: 'snapshot', members: [] })
            for (const { event, timer } of typing.values()) {
                clearTimeout(timer)
                receive({ ...event, isTyping: false })
            }
            typing.clear()
            for (const [streamId, preview] of previews) discardPreview(streamId, preview)
        },
    }
}
