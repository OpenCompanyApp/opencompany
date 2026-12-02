import { mount } from '@vue/test-utils'
import { expect, it } from 'vitest'
import DocumentDiffViewer from './DocumentDiffViewer.vue'
import type { DocumentItem, DocumentVersion } from '../types'

it('places both versions in the modal body and restores the selected snapshot', async () => {
  const snapshot: DocumentVersion = {
    id: 'snapshot', document_id: 'doc', title: 'Plan', content: '<p>Earlier text</p>',
    content_format: 'html', version_number: 1, change_description: null, author: null, created_at: null,
  }
  const document: DocumentItem = {
    id: 'doc', title: 'Plan', content: '<p>Current text</p>', contentFormat: 'html',
    parentId: null, isSystem: false, isFolder: false, color: null, icon: null,
    createdAt: null, updatedAt: null,
  }
  const modal = mount(DocumentDiffViewer, {
    props: { open: true, versions: [snapshot], currentDocument: document },
    global: {
      stubs: { Modal: { template: '<div><slot /><slot name="footer" /></div>' }, Icon: true },
    },
  })

  expect(modal.text()).toContain('Earlier text')
  expect(modal.text()).toContain('Current text')
  await modal.get('button').trigger('click')
  expect(modal.emitted('restore')).toEqual([['snapshot']])
})
