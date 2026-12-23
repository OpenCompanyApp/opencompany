import { expect, it } from 'vitest'
import { formatCost } from './cost'

it('keeps unknown, free and very small costs apart', () => {
  expect([null, 0, 0.00003, 0.0012, 12.5].map(formatCost)).toEqual(['—', '$0.00', '<$0.0001', '$0.0012', '$12.50'])
})
