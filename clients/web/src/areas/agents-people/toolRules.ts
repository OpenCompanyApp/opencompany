import type { components } from '@/api/schema'

type Schema = components['schemas']
export type Tool = Schema['AgentToolDecision']
type Rule = Schema['AgentToolRule']

export type Choice = 'default' | 'allow' | 'approval' | 'deny'

export const choices: { value: Choice; label: string }[] = [
  { value: 'default', label: 'Default' },
  { value: 'allow', label: 'Allow' },
  { value: 'approval', label: 'Ask first' },
  { value: 'deny', label: 'Deny' },
]

export function choiceOf(rule: Rule | null): Choice {
  if (!rule) return 'default'
  if (rule.permission === 'deny') return 'deny'
  return rule.requires_approval ? 'approval' : 'allow'
}

export function ruleFor(choice: Choice): Rule | null {
  if (choice === 'default') return null
  return { permission: choice === 'deny' ? 'deny' : 'allow', requires_approval: choice === 'approval' }
}

/** Say what happens to a call when the tool's own rule does not tell the whole story. */
export function outcome({ rule, enabled, requires_approval }: Tool): string {
  const choice = choiceOf(rule)
  if (!enabled) return choice === 'deny' ? '' : 'Another rule denies this now.'
  return requires_approval && choice !== 'approval' ? 'Needs approval now.' : ''
}

/**
 * The complete rule set after the person's changes. The server replaces the whole
 * set, so a stored rule stays only when it is in here. A tool without a rule is
 * left out: an explicit allow would lift an approval that the workspace asks for.
 */
export function toolGrants(tools: Tool[]): Schema['AgentToolGrantSet']['grants'] {
  return tools.flatMap(({ id, rule }) => (rule ? [{ scope_key: id, ...rule }] : []))
}
