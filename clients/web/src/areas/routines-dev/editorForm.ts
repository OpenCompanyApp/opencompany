import type { Routine } from './queries'
import type { CreateRoutineInput } from './mutations'

export function editorForm(routine?: Routine) {
    return {
        name: routine?.name ?? '',
        kind: (routine?.kind === 'script' ? 'script' : 'agent') as 'agent' | 'script',
        agentId: routine?.agent?.id ?? '',
        instructions: routine?.instructions ?? '',
        script: routine?.script ?? '',
        cronExpression: routine?.cron_expression ?? '0 9 * * 1-5',
        timezone: routine?.timezone ?? Intl.DateTimeFormat().resolvedOptions().timeZone ?? 'UTC',
        keepHistory: routine?.keep_history ?? true,
        notify: routine?.notify ?? 'always',
    }
}

/** Submit only the body for the selected runtime, preserving exact Ruby text. */
export function routineInput(form: ReturnType<typeof editorForm>): CreateRoutineInput {
    return {
        name: form.name.trim(),
        kind: form.kind,
        agent_id: form.agentId,
        instructions: form.kind === 'agent' ? form.instructions.trim() : undefined,
        script: form.kind === 'script' ? form.script : undefined,
        cron_expression: form.cronExpression,
        timezone: form.timezone,
        keep_history: form.keepHistory,
        notify: form.notify,
    }
}

export function canSaveRoutine(form: ReturnType<typeof editorForm>): boolean {
    const content = form.kind === 'script' ? form.script : form.instructions
    return !!(form.name.trim() && form.agentId && form.cronExpression && content.trim())
}

export const standardTimezones = [
    'UTC', 'America/New_York', 'America/Chicago', 'America/Denver', 'America/Los_Angeles',
    'America/Sao_Paulo', 'Europe/London', 'Europe/Paris', 'Europe/Berlin', 'Europe/Amsterdam',
    'Europe/Moscow', 'Asia/Dubai', 'Asia/Kolkata', 'Asia/Singapore', 'Asia/Tokyo', 'Asia/Shanghai',
    'Australia/Sydney', 'Pacific/Auckland',
]
