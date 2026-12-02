import { execSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

/** Prepare the documented fixtures once for both color schemes. The backend supplies its own hook. */
export default function seed() {
    const command = process.env.E2E_SEED_CMD
    const db = process.env.E2E_DB_DATABASE
    if (!command && (!db || !db.endsWith('_e2e'))) {
        throw new Error('Set E2E_DB_DATABASE to a dedicated database ending in _e2e, or supply E2E_SEED_CMD.')
    }

    execSync(command ?? 'php artisan migrate:fresh --seed --seeder=E2ESeeder', {
        cwd: fileURLToPath(new URL('../../../', import.meta.url)),
        env: { ...process.env, ...(command ? {} : { DB_DATABASE: db }) },
        stdio: 'inherit',
    })
}
