import { Marked, type Token, type Tokens } from 'marked'

const isCheckbox = (token: Token) => token.type === 'checkbox'

/** A loose item holds its checkbox inside the first paragraph. */
const withoutCheckbox = (tokens: Token[]): Token[] => tokens
  .filter(token => !isCheckbox(token))
  .map(token => token.type === 'paragraph'
    ? { ...token, tokens: (token as Tokens.Paragraph).tokens.filter(child => !isCheckbox(child)) } as Token
    : token)

// A private instance, because the chat adds its own code blocks and line breaks
// to the shared one and what the editor receives is saved with the document.
const markdown = new Marked({
  gfm: true,
  renderer: {
    /** Write a task list the way the editor stores it. Plain checkboxes would become bullets. */
    list({ ordered, items }) {
      if (ordered || !items.every(item => item.task)) return false
      const rows = items.map(item =>
        `<li data-type="taskItem" data-checked="${!!item.checked}">${this.parser.parse(withoutCheckbox(item.tokens))}</li>`)
      return `<ul data-type="taskList">${rows.join('')}</ul>`
    },
    /** The editor has no numbered or mixed task lists. Keep the mark as text there, so saving loses nothing. */
    checkbox: ({ checked }) => checked ? '[x] ' : '[ ] ',
  },
})

/** Convert a stored Markdown document to the HTML the document editor reads. */
export const documentHtml = (source: string) => markdown.parse(source, { async: false })
