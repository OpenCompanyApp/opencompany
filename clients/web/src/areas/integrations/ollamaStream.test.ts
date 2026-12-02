import { describe, expect, it, vi } from 'vitest'
import { readOllamaPull } from './ollamaStream'

function stream(...chunks: string[]) {
  const encoder = new TextEncoder()
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(encoder.encode(chunk))
      controller.close()
    },
  })
}

describe('Ollama pull progress', () => {
  it('reassembles split frames and reports only progress before completion', async () => {
    const progress = vi.fn()
    await readOllamaPull(stream(
      ': keepalive\r\n\r\ndata: {"status":"pull',
      'ing","percent":31}\r\n\r\ndata: {"status":"success","done":true,"success":true}\n\n',
    ), progress)
    expect(progress).toHaveBeenCalledExactlyOnceWith({ status: 'pulling', percent: 31 })
  })

  it('reports server failure and rejects an incomplete stream', async () => {
    await expect(readOllamaPull(stream('data: {"done":true,"success":false,"error":"Runtime unavailable."}\n\n'), vi.fn()))
      .rejects.toThrow('Runtime unavailable.')
    await expect(readOllamaPull(stream('data: {"status":"pulling"}\n\n'), vi.fn()))
      .rejects.toThrow('before completion')
  })
})
