import assert from 'node:assert/strict';
import { execSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';

// Any implementation can provide this HTTP origin. Run against a disposable
// instance: on an empty database the test creates its first human/workspace.
assert.ok(process.env.E2E_BASE_URL, 'Set E2E_BASE_URL to the disposable server origin');
const base = new URL(process.env.E2E_BASE_URL);
assert.ok(['http:', 'https:'].includes(base.protocol), 'E2E_BASE_URL must use HTTP or HTTPS');

if (process.env.E2E_SEED_CMD) {
    execSync(process.env.E2E_SEED_CMD, { stdio: 'inherit' });
}

const cookies = new Map();

async function call(method, path, status, { body, csrf = true, code } = {}) {
    const headers = { Accept: 'application/json', Origin: base.origin };
    if (cookies.size) {
        headers.Cookie = [...cookies].map(([key, value]) => `${key}=${value}`).join('; ');
    }
    if (csrf && !['GET', 'HEAD'].includes(method) && cookies.has('XSRF-TOKEN')) {
        headers['X-XSRF-TOKEN'] = decodeURIComponent(cookies.get('XSRF-TOKEN'));
    }
    if (body !== undefined) {
        headers['Content-Type'] = 'application/json';
    }

    const response = await fetch(new URL(`/api/v1${path}`, base), {
        method,
        headers,
        body: JSON.stringify(body),
        redirect: 'manual',
        signal: AbortSignal.timeout(15_000),
    });
    for (const header of response.headers.getSetCookie()) {
        const [pair, ...attributes] = header.split(';');
        const separator = pair.indexOf('=');
        const key = pair.slice(0, separator);
        const value = pair.slice(separator + 1);
        if (!value || attributes.some((attribute) => /^\s*max-age=0$/i.test(attribute))) {
            cookies.delete(key);
        } else {
            cookies.set(key, value);
        }
    }

    assert.equal(response.status, status, `${method} ${path.replace(/\?.*$/, '')} returned an unexpected status`);
    if (status === 202 || status === 204) {
        assert.equal(await response.text(), '');
        return response;
    }

    assert.match(response.headers.get('content-type') ?? '', /^application\/json(?:;|$)/i);
    const json = await response.json();
    if (code) {
        assert.equal(json.code, code);
        assert.equal(typeof json.message, 'string');
    }
    return { response, json };
}

const { json: config } = await call('GET', '/client-config', 200);
assert.match(config.spa_base_path, /^\//);
assert.ok(config.realtime === null || ['reverb', 'stream'].includes(config.realtime.driver));
const { json: setup } = await call('GET', '/setup', 200);
assert.equal(config.auth.setup_required, setup.required);
await call('GET', '/me', 401, { code: 'unauthenticated' });
await call('GET', '/auth/csrf', 204);
assert.ok(cookies.has('XSRF-TOKEN'));

let email = process.env.E2E_TEST_EMAIL;
let password = process.env.E2E_TEST_PASSWORD;
if (setup.required) {
    email ??= `conformance-${randomUUID()}@example.test`;
    password ??= randomUUID();
    const { json: entry } = await call('POST', '/setup', 201, {
        body: { name: 'API conformance', email, password, password_confirmation: password, workspace_name: 'Conformance' },
    });
    assert.equal(entry.me.user.email, email);
    assert.ok(entry.me.memberships.some(({ workspace, role }) => workspace.id === entry.workspace.id && role === 'owner'));
    await call('POST', '/auth/logout', 204);
} else {
    assert.ok(email && password, 'Set E2E_TEST_EMAIL and E2E_TEST_PASSWORD for a seeded account with a workspace');
}

await call('POST', '/setup', 403, { code: 'setup_complete' });
await call('POST', '/auth/login', 419, { body: { email, password }, csrf: false, code: 'csrf_mismatch' });
await call('POST', '/auth/login', 422, {
    body: { email, password: `invalid-${randomUUID()}` },
    code: 'invalid_credentials',
});

const { json: login } = await call('POST', '/auth/login', 200, { body: { email, password } });
const { json: me } = await call('GET', '/me', 200);
assert.equal(typeof me.user.id, 'string');
assert.equal(me.user.id, login.user.id);
assert.equal(me.user.email, email);
assert.ok(me.memberships.length > 0, 'Seeded account must have a workspace');

const seen = new Set();
let next = null;
do {
    const query = next === null ? '?limit=1' : `?limit=1&cursor=${encodeURIComponent(next)}`;
    const { json: list } = await call('GET', `/workspaces${query}`, 200);
    assert.equal(list.data.length, 1);
    const [item] = list.data;
    assert.ok(!seen.has(item.id), 'Workspace cursor repeated an ID');
    const { json: workspace } = await call('GET', `/workspaces/${encodeURIComponent(item.id)}`, 200);
    assert.equal(workspace.id, item.id);
    seen.add(item.id);
    next = list.meta.next_cursor;
    assert.equal(list.meta.has_more, next !== null);
    assert.ok(seen.size <= me.memberships.length);
} while (next !== null);
assert.deepEqual(seen, new Set(me.memberships.map(({ workspace }) => workspace.id)));

await call('GET', `/workspaces/${randomUUID()}`, 404, { code: 'not_found' });
await call('POST', '/auth/logout', 204);
await call('GET', '/me', 401, { code: 'unauthenticated' });
// A backend can seed a viewer, a visible channel and an unread notification.
const viewerEmail = process.env.E2E_VIEWER_EMAIL;
const viewerPassword = process.env.E2E_VIEWER_PASSWORD;
if (viewerEmail || viewerPassword) {
    assert.ok(viewerEmail && viewerPassword, 'Set both E2E_VIEWER_EMAIL and E2E_VIEWER_PASSWORD');
    await call('GET', '/auth/csrf', 204);
    const { json: viewer } = await call('POST', '/auth/login', 200, {
        body: { email: viewerEmail, password: viewerPassword },
    });
    const membership = viewer.memberships.find(({ role }) => role === 'viewer');
    assert.ok(membership, 'The fixture account needs a viewer membership');
    const workspace = `/workspaces/${encodeURIComponent(membership.workspace.id)}`;

    const { json: channels } = await call('GET', `${workspace}/channels?limit=1`, 200);
    assert.ok(channels.data.length, 'The viewer fixture needs a readable channel');
    const channel = `${workspace}/channels/${encodeURIComponent(channels.data[0].id)}`;
    await call('PUT', `${channel}/read`, 204);
    await call('PUT', `${channel}/typing`, 204, { body: { is_typing: true } });
    await call('PUT', `${channel}/typing`, 204, { body: { is_typing: false } });
    await call('POST', `${channel}/messages`, 403, { body: { content: 'Viewer probe' }, code: 'role_read_only' });

    await call('PUT', `${workspace}/people/me/presence`, 204, { body: { presence: 'away' } });
    const { json: person } = await call('GET', `${workspace}/people/${encodeURIComponent(viewer.user.id)}`, 200);
    assert.equal(person.presence, 'away');
    assert.ok(person.last_seen_at);

    const { json: inbox } = await call('GET', `${workspace}/notifications?unread_only=true&limit=1`, 200);
    assert.ok(inbox.data.length, 'The viewer fixture needs an unread notification');
    const notification = `${workspace}/notifications/${encodeURIComponent(inbox.data[0].id)}`;
    const { json: read } = await call('PATCH', notification, 200, { body: { is_read: true } });
    assert.equal(read.is_read, true);
    await call('PATCH', notification, 200, { body: { is_read: false } });
    await call('POST', `${workspace}/notifications/mark-all-read`, 204);
    const { json: unread } = await call('GET', `${workspace}/notifications/unread-count`, 200);
    assert.equal(unread.count, 0);
    await call('POST', '/auth/logout', 204);
}

const invalid = { email: `invalid-${randomUUID()}@example.test`, password: 'invalid-password' };
for (let attempt = 0; attempt < 5; attempt++) {
    await call('POST', '/auth/login', 422, { body: invalid, code: 'invalid_credentials' });
}
const { response: limited } = await call('POST', '/auth/login', 429, { body: invalid, code: 'rate_limited' });
assert.match(limited.headers.get('retry-after') ?? '', /^\d+$/);
console.log('OpenCompany v1 HTTP conformance passed');
