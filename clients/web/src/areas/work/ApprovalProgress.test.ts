import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import ApprovalProgress from './ApprovalProgress.vue'
import { isApprovalOpen } from './approvalStatus'
import type { Approval } from './types'

const decided_at = '2026-12-03T13:42:00.000Z'
const approval = {
  status: 'partially_approved',
  required_approvals: 2,
  decisions: [{ actor: { id: 'human', type: 'human', name: 'Taylor', avatar_url: null }, decision: 'approved', decided_at }],
} satisfies Pick<Approval, 'status' | 'required_approvals' | 'decisions'>

function render(value: Pick<Approval, 'status' | 'required_approvals' | 'decisions'>) {
  return mount(ApprovalProgress, { props: { approval: value }, global: { stubs: ['AgentAvatar'] } })
}

it('shows who decided and what remains while the approval is open', () => {
  const wrapper = render(approval)
  expect(isApprovalOpen(approval.status)).toBe(true)
  expect(wrapper.text()).toContain('1 of 2 approvals')
  expect(wrapper.text()).toContain('Waiting for 1 more')
  expect(wrapper.get('[aria-label="Recorded decisions"]').text()).toContain('Approved by Taylor')
  expect(wrapper.get('time').attributes('datetime')).toBe(decided_at)
})

it('counts approvals only and shows the rejection even when the quorum was not met', () => {
  const wrapper = render({ ...approval, status: 'rejected', decisions: [{ ...approval.decisions[0]!, decision: 'rejected' }] })
  expect(isApprovalOpen('rejected')).toBe(false)
  expect(wrapper.text()).toContain('0 of 2 approvals')
  expect(wrapper.text()).toContain('Rejected by Taylor')
  expect(wrapper.text()).not.toContain('Waiting')
})

it('shows PHP decision history without rendering a quorum count', () => {
  const wrapper = render({ ...approval, status: 'approved', required_approvals: 1 })
  expect(wrapper.text()).toContain('Approved by Taylor')
  expect(wrapper.text()).not.toContain('of 1 approvals')
})
