import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse } from 'yaml';

const action = process.argv[2];
if (!['lint', 'bundle'].includes(action)) {
    throw new Error('Expected lint or bundle');
}

const directory = fileURLToPath(new URL('../../api/openapi/', import.meta.url));
const readYaml = (file) => parse(readFileSync(resolve(directory, file), 'utf8'));
const pointer = (key) => key.replaceAll('~', '~0').replaceAll('/', '~1');
const root = readYaml('shared.yaml');
root.paths = {};
root['x-realtime'] = readYaml('realtime.yaml');

// Keep references relative to their owning file, including the shared
// schemas. An area only needs to add its YAML file to be picked up here.
for (const [section, entries] of Object.entries(root.components)) {
    for (const key of Object.keys(entries)) {
        entries[key] = { $ref: `../shared.yaml#/components/${section}/${pointer(key)}` };
    }
}

for (const file of readdirSync(resolve(directory, 'areas')).filter((name) => name.endsWith('.yaml')).sort()) {
    const { paths, tags = [] } = readYaml(`areas/${file}`);
    if (paths === null || typeof paths !== 'object' || Array.isArray(paths)) {
        throw new Error(`${file} must declare a paths mapping`);
    }

    for (const tag of tags) {
        if (root.tags.some(({ name }) => name === tag.name)) {
            throw new Error(`Duplicate OpenAPI tag ${tag.name} in ${file}`);
        }
        root.tags.push(tag);
    }

    for (const path of Object.keys(paths)) {
        if (Object.hasOwn(root.paths, path)) {
            throw new Error(`Duplicate OpenAPI path ${path} in ${file}`);
        }

        root.paths[path] = { $ref: `../areas/${file}#/paths/${pointer(path)}` };
    }
}

const scratch = mkdtempSync(resolve(directory, '.assemble-'));
try {
    const input = resolve(scratch, 'openapi.json');
    writeFileSync(input, JSON.stringify(root, null, 2));
    const args = [action, input, '--config', resolve(directory, 'redocly.yaml')];
    if (action === 'bundle') {
        args.push('--output', resolve(directory, 'dist/openapi.yaml'), '--component-renaming-conflicts-severity', 'error');
    }

    const cli = fileURLToPath(new URL('../../node_modules/@redocly/cli/bin/cli.js', import.meta.url));
    const result = spawnSync(process.execPath, [cli, ...args], { stdio: 'inherit' });
    if (result.error) {
        throw result.error;
    }
    process.exitCode = result.status ?? 1;
} finally {
    rmSync(scratch, { recursive: true, force: true });
}
