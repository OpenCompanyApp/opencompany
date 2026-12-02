import { existsSync } from 'node:fs'

// Node-only Avok image builds copy the client without the Laravel front
// controller and consume the standalone distribution at public/next.
export const publishesForLaravel = existsSync(new URL('../../../public/index.php', import.meta.url))
export const assetsDirectory = publishesForLaravel ? 'app-assets' : 'assets'
