import { expect, it } from 'vitest'
import { providerKind } from './queries'

it('resolves integration categories to their provider endpoint family', () => {
  expect(providerKind('web-providers')).toBe('web')
  expect(providerKind('ai-models')).toBe('ai')
  expect(providerKind('chat-providers')).toBe('chat')
})
