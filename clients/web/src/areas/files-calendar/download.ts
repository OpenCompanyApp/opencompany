export function downloadBlob(data: Blob, name: string): void {
  const url = URL.createObjectURL(data)
  const link = document.createElement('a')
  link.download = name
  link.href = url
  link.click()
  // Keep the URL alive until the browser has started processing navigation.
  window.setTimeout(() => URL.revokeObjectURL(url), 1_000)
}
