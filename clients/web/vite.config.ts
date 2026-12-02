import { fileURLToPath } from 'node:url'
import { defineConfig, loadEnv } from 'vite'
import vue from '@vitejs/plugin-vue'
import tailwind from '@tailwindcss/vite'
import { assetsDirectory } from './scripts/build-layout.mjs'

export default defineConfig(({ mode }) => {
    const env = loadEnv(mode, process.cwd(), '')
    const target = env.SPA_DEV_BACKEND || 'http://opencompany.test'
    const mount = '/' + (env.VITE_SPA_BASE_PATH || '/').split('/').filter(Boolean).join('/')
    const base = mount === '/next' ? '/' : mount
    // Keep asset and router mount paths aligned in the deployed build.
    return {
        base: base === '/' ? base : base + '/',
        plugins: [vue(), tailwind()],
        resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
        build: {
            outDir: '.build',
            assetsDir: assetsDirectory,
            emptyOutDir: true,
            rollupOptions: {
                input: {
                    app: fileURLToPath(new URL('./index.html', import.meta.url)),
                    telegram: fileURLToPath(new URL('./telegram.html', import.meta.url)),
                },
            },
        },
        server: {
            proxy: {
                '/api': { target, changeOrigin: true },
                '/email/verify/': { target, changeOrigin: true },
                '/verify-email/': { target, changeOrigin: true },
                '/telegram/link/': { target, changeOrigin: true },
                '/favicon.svg': { target, changeOrigin: true },
                '/storage': { target, changeOrigin: true },
                '/app/': { target, changeOrigin: true, ws: true },
            },
        },
    }
})
