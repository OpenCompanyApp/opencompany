import { describe, expect, it, vi } from 'vitest'
import { collectPages, routinesKey } from './queries'
import { canSaveRoutine, editorForm, routineInput } from './editorForm'

describe('routines area data', () => {
    it('follows opaque cursors so status totals and select all use the complete list', async () => {
        const load = vi.fn()
            .mockResolvedValueOnce({ data: [{ id: 'one' }], meta: { next_cursor: 'first-cursor' } })
            .mockResolvedValueOnce({ data: [{ id: 'two' }], meta: { next_cursor: 'second-cursor' } })
            .mockResolvedValueOnce({ data: [{ id: 'three' }], meta: { next_cursor: null } })

        expect(await collectPages(load)).toEqual([{ id: 'one' }, { id: 'two' }, { id: 'three' }])
        expect(load.mock.calls).toEqual([[undefined], ['first-cursor'], ['second-cursor']])
        expect(routinesKey('workspace-one')).not.toEqual(routinesKey('workspace-two'))
    })

    it('does not present partial inventory when a later page fails', async () => {
        const load = vi.fn()
            .mockResolvedValueOnce({ data: [{ id: 'one' }], meta: { next_cursor: 'first-cursor' } })
            .mockRejectedValueOnce(new Error('Workspace unavailable'))

        await expect(collectPages(load)).rejects.toThrow('Workspace unavailable')
    })

    it('submits only the chosen runtime body and preserves exact script whitespace', () => {
        const form = editorForm()
        form.name = '  Daily summary '
        form.agentId = 'agent-1'
        form.instructions = '  Summarize the day. '
        form.script = '  puts "summary"\n'

        expect(canSaveRoutine(form)).toBe(true)
        expect(routineInput(form)).toMatchObject({
            name: 'Daily summary', kind: 'agent', agent_id: 'agent-1',
            instructions: 'Summarize the day.', script: undefined,
        })

        form.kind = 'script'
        expect(routineInput(form)).toMatchObject({ kind: 'script', script: form.script, instructions: undefined })
        form.script = ' '
        expect(canSaveRoutine(form)).toBe(false)
    })
})
