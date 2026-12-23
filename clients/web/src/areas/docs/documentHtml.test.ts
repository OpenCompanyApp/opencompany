import { generateHTML, generateJSON } from '@tiptap/core'
import TaskItem from '@tiptap/extension-task-item'
import TaskList from '@tiptap/extension-task-list'
import StarterKit from '@tiptap/starter-kit'
import { expect, it } from 'vitest'
import '@/composables/useMarkdown'
import { documentHtml } from './documentHtml'

const extensions = [StarterKit, TaskList, TaskItem.configure({ nested: true })]

/** What the editor would save after it opens the Markdown. */
function open(source: string) {
  const body = document.createElement('div')
  body.innerHTML = generateHTML(generateJSON(documentHtml(source), extensions), extensions)
  return body
}

const tasks = (body: HTMLElement) => [...body.querySelectorAll<HTMLElement>('li[data-type="taskItem"]')]
  .map(item => [item.dataset.checked, item.querySelector('p')?.textContent])

it('opens tight, loose and nested task lists as tasks', () => {
  expect(tasks(open('- [ ] Call **the** bank\n- [x] Send invoice\n  - [x] Attach PDF'))).toEqual([
    ['false', 'Call the bank'], ['true', 'Send invoice'], ['true', 'Attach PDF'],
  ])
  expect(tasks(open('- [ ] First\n\n- [x] Second\n\n  More text'))).toEqual([['false', 'First'], ['true', 'Second']])
})

it('keeps the marks of lists that the editor cannot show as tasks', () => {
  const mixed = open('- [x] Done\n- Plain')
  expect(tasks(mixed)).toEqual([])
  expect([...mixed.querySelectorAll('li')].map(item => item.textContent)).toEqual(['[x] Done', 'Plain'])
  expect(open('1. [ ] Numbered').querySelector('ol')?.textContent).toBe('[ ] Numbered')
})

it('does not save the decoration that chat adds to code', () => {
  expect(documentHtml('```rust\nlet a = 1;\n```')).toBe('<pre><code class="language-rust">let a = 1;\n</code></pre>\n')
})
