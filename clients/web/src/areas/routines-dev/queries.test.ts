import { describe, expect, it } from 'vitest'
import { routinesKey } from './queries'
import { canSaveRoutine, editorForm, routineInput } from './editorForm'

describe('routines area data', () => {
    it('scopes inventories by workspace', () => {
        expect(routinesKey('workspace-one')).not.toEqual(routinesKey('workspace-two'))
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
