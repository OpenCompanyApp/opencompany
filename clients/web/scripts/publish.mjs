import { chmod, copyFile, cp, mkdir, readdir, rename, rm } from 'node:fs/promises'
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
const stagedAssets = resolve(buildDir, 'app-assets')
const publicAssets = resolve(publicDir, 'app-assets')

// The worktree can run under a restrictive umask. Only these generated
// public files need to be readable by the separate static web server user.
await chmod(stagedAssets, 0o755)
for (const entry of await readdir(stagedAssets, { recursive: true, withFileTypes: true })) {
    await chmod(resolve(entry.parentPath, entry.name), entry.isDirectory() ? 0o755 : 0o644)
}
await mkdir(publicDir, { recursive: true })

// Copy new hashed files before replacing the entry documents. Retain old
// chunks for browser tabs that still have an earlier entry loaded.
await cp(stagedAssets, publicAssets, { recursive: true })
await chmod(publicAssets, 0o755)
for (const [source, target] of [['index.html', 'spa.html'], ['telegram.html', 'telegram.html']]) {
    const destination = resolve(publicDir, target)
    const temp = destination + '.' + process.pid
    await copyFile(resolve(buildDir, source), temp)
    await chmod(temp, 0o644)
    await rename(temp, destination)
}
await rm(buildDir, { recursive: true })
// The previous build used public/next. Remove it so servers that resolve
// existing static files first cannot bypass the migration redirects.
await rm(resolve(root, '../../public/next'), { recursive: true, force: true })
