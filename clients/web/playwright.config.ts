import { defineConfig } from '@playwright/test'

export default defineConfig({
    testDir: './e2e',
    globalSetup: './e2e/seed.ts',
    workers: 1,
    retries: 0,
    timeout: 75_000,
    expect: { timeout: 15_000 },
    use: {
        baseURL: process.env.E2E_BASE_URL ?? 'http://opencompany.test',
        trace: 'retain-on-failure',
        // Keep service worker fetches from bypassing the context egress guard.
        serviceWorkers: 'block',
    },
    projects: [
        { name: 'light', use: { colorScheme: 'light' } },
        { name: 'dark', use: { colorScheme: 'dark' } },
    ],
})
