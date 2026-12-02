type Progress = { status: string; percent: number }

/** Consume SSE frames across network chunks and require an explicit terminal frame. */
export async function readOllamaPull(stream: ReadableStream<Uint8Array>, notify: (progress: Progress) => void): Promise<void> {
  const reader = stream.getReader()
  const decoder = new TextDecoder()
  let buffered = ''
  let percent = 0

  try {
    while (true) {
      const { value, done } = await reader.read()
      buffered += decoder.decode(value, { stream: !done })
      const frames = buffered.split(/\r?\n\r?\n/)
      buffered = frames.pop() ?? ''

      for (const frame of frames) {
        const data = frame.split(/\r?\n/)
          .filter(line => line.startsWith('data:'))
          .map(line => line.slice(5).replace(/^ /, ''))
          .join('\n')
        if (!data) continue

        const event = JSON.parse(data) as { done?: boolean; success?: boolean; error?: string; status?: string; percent?: number }
        if (event.done) {
          if (!event.success) throw new Error(event.error || 'Ollama could not complete the model pull.')
          return
        }
        if (typeof event.percent === 'number') percent = event.percent
        if (event.status) notify({ status: event.status, percent })
      }

      if (done) throw new Error('The model pull ended before completion.')
    }
  } finally {
    await reader.cancel().catch(() => undefined)
    reader.releaseLock()
  }
}
