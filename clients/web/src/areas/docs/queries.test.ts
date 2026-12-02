import { expect, it } from 'vitest'
import { docsKeys } from './queries'

it('keeps comments for different workspaces in separate cache entries', () => {
  expect(docsKeys.comments('a', 'doc')).not.toEqual(docsKeys.comments('b', 'doc'))
})
