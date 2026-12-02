import { Extension, type Editor } from '@tiptap/core'
import Suggestion, { type SuggestionOptions } from '@tiptap/suggestion'
import { VueRenderer } from '@tiptap/vue-3'
import tippy, { type Instance as TippyInstance } from 'tippy.js'
import SlashCommandList from './SlashCommandList.vue'

export interface SlashCommandItem {
  id: string
  label: string
  description: string
  icon: string
  command: (editor: Editor) => void
  aliases?: string[]
}

export const slashCommandItems: SlashCommandItem[] = [
  {
    id: 'heading1',
    label: 'Heading 1',
    description: 'Large section heading',
    icon: 'ph:text-h-one',
    aliases: ['h1'],
    command: (editor) => editor.chain().focus().toggleHeading({ level: 1 }).run(),
  },
  {
    id: 'heading2',
    label: 'Heading 2',
    description: 'Medium section heading',
    icon: 'ph:text-h-two',
    aliases: ['h2'],
    command: (editor) => editor.chain().focus().toggleHeading({ level: 2 }).run(),
  },
  {
    id: 'heading3',
    label: 'Heading 3',
    description: 'Small section heading',
    icon: 'ph:text-h-three',
    aliases: ['h3'],
    command: (editor) => editor.chain().focus().toggleHeading({ level: 3 }).run(),
  },
  {
    id: 'bulletList',
    label: 'Bullet List',
    description: 'Unordered list with bullet points',
    icon: 'ph:list-bullets',
    aliases: ['ul', 'bullets'],
    command: (editor) => editor.chain().focus().toggleBulletList().run(),
  },
  {
    id: 'numberedList',
    label: 'Numbered List',
    description: 'Ordered list with numbers',
    icon: 'ph:list-numbers',
    aliases: ['ol', 'ordered'],
    command: (editor) => editor.chain().focus().toggleOrderedList().run(),
  },
  {
    id: 'taskList',
    label: 'Task List',
    description: 'List with checkboxes',
    icon: 'ph:check-square',
    aliases: ['todo', 'checklist'],
    command: (editor) => editor.chain().focus().toggleTaskList().run(),
  },
  {
    id: 'blockquote',
    label: 'Quote',
    description: 'Block quotation',
    icon: 'ph:quotes',
    aliases: ['quote', 'blockquote'],
    command: (editor) => editor.chain().focus().toggleBlockquote().run(),
  },
  {
    id: 'codeBlock',
    label: 'Code Block',
    description: 'Code snippet with syntax highlighting',
    icon: 'ph:code-block',
    aliases: ['code', 'pre'],
    command: (editor) => editor.chain().focus().toggleCodeBlock().run(),
  },
  {
    id: 'image',
    label: 'Image',
    description: 'Insert an image from URL',
    icon: 'ph:image',
    aliases: ['img', 'picture'],
    command: (editor) => {
      const url = window.prompt('Image URL')
      if (url) {
        editor.chain().focus().setImage({ src: url }).run()
      }
    },
  },
  {
    id: 'table',
    label: 'Table',
    description: 'Insert a 3x3 table',
    icon: 'ph:table',
    aliases: ['grid'],
    command: (editor) => editor.chain().focus().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run(),
  },
  {
    id: 'divider',
    label: 'Divider',
    description: 'Horizontal line separator',
    icon: 'ph:minus',
    aliases: ['hr', 'separator', 'line'],
    command: (editor) => editor.chain().focus().setHorizontalRule().run(),
  },
]

function filterItems(query: string): SlashCommandItem[] {
  const q = query.toLowerCase()
  return slashCommandItems.filter((item) => {
    return (
      item.label.toLowerCase().includes(q) ||
      item.description.toLowerCase().includes(q) ||
      item.aliases?.some((alias) => alias.toLowerCase().includes(q))
    )
  })
}

type SlashSuggestion = Omit<SuggestionOptions<SlashCommandItem, SlashCommandItem>, 'editor'>

function tooltipRect(clientRect?: (() => DOMRect | null) | null) {
  const initial = clientRect?.()
  return initial ? () => clientRect?.() ?? initial : undefined
}

export const SlashCommands = Extension.create<{ suggestion: SlashSuggestion }>({
  name: 'slashCommands',

  addOptions() {
    return {
      suggestion: {
        char: '/',
        command: ({ editor, range, props }) => {
          editor.chain().focus().deleteRange(range).run()
          props.command(editor)
        },
        items: ({ query }) => filterItems(query),
        render: () => {
          let component: VueRenderer | undefined
          let popup: TippyInstance | undefined

          return {
            onStart: props => {
              component = new VueRenderer(SlashCommandList, {
                props: { items: props.items, command: props.command },
                editor: props.editor,
              })

              const getReferenceClientRect = tooltipRect(props.clientRect)
              if (!getReferenceClientRect || !component.element) return

              popup = tippy(document.body, {
                getReferenceClientRect,
                appendTo: () => document.body,
                content: component.element,
                showOnCreate: true,
                interactive: true,
                trigger: 'manual',
                placement: 'bottom-start',
                maxWidth: 'none',
              })
            },
            onUpdate: props => {
              component?.updateProps({ items: props.items, command: props.command })
              const getReferenceClientRect = tooltipRect(props.clientRect)
              if (getReferenceClientRect) popup?.setProps({ getReferenceClientRect })
            },
            onKeyDown: ({ event }) => {
              if (event.key === 'Escape' && popup) {
                popup.hide()
                return true
              }
              const list = component?.ref as { onKeyDown?: (event: KeyboardEvent) => boolean } | undefined
              return list?.onKeyDown?.(event) ?? false
            },
            onExit: () => {
              popup?.destroy()
              component?.destroy()
            },
          }
        },
      },
    }
  },

  addProseMirrorPlugins() {
    return [
      Suggestion<SlashCommandItem, SlashCommandItem>({
        editor: this.editor,
        ...this.options.suggestion,
      }),
    ]
  },
})
