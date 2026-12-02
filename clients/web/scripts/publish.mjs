import { copyFile, cp, mkdir, rename, rm } from 'node:fs/promises'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { loadEnv } from 'vite'

const root = fileURLToPath(new URL('../', import.meta.url))
const env = loadEnv('production', root, '')
const mount = (env.VITE_SPA_BASE_PATH ?? '/').split('/').filter(Boolean)
if (mount.some(segment => !/^[a-zA-Z0-9_-]+$/.test(segment)) || mount[0] === 'next') {
    throw new Error('Invalid SPA mount. /next is reserved for permanent redirects.')
}

const publicDir = resolve(root, '../../public', ...mount)
const buildDir = resolve(root, '.build')
await mkdir(publicDir, { recursive: true })

// Copy new hashed files before replacing the entry documents. Retain old
// chunks for browser tabs that still have an earlier entry loaded.
await cp(resolve(buildDir, 'app-assets'), resolve(publicDir, 'app-assets'), { recursive: true })
for (const [source, target] of [['index.html', 'spa.html'], ['telegram.html', 'telegram.html']]) {
    const destination = resolve(publicDir, target)
    const temp = destination + '.' + process.pid
    await copyFile(resolve(buildDir, source), temp)
    await rename(temp, destination)
}
await rm(buildDir, { recursive: true })
