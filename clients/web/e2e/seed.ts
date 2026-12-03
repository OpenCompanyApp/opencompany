import { execSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

/** Prepare the documented fixtures once for both color schemes. The backend supplies its own hook. */
export default function seed() {
    execSync(process.env.E2E_SEED_CMD ?? 'avok e2e:seed', {
        cwd: fileURLToPath(new URL('../../../', import.meta.url)),
        stdio: 'inherit',
    })
}
