# mruby console browser regression

The routines and developer Playwright spec signs into a seeded workspace and
exercises the built SPA against the backend. The Laravel smoke job installs
the checksum-pinned mruby engine before running the browser.

The console coverage checks that validation leaves the output and return
value empty, the keyboard shortcut executes Ruby, and a syntax diagnostic
renders repair guidance and a Monaco marker. Editing the source clears that
marker while leaving the last result visible.

Run the area spec against a disposable backend with built SPA assets and an
installed engine. Use the fixture and seeding options in the
[SPA README](../../clients/web/README.md).

```sh
npm run e2e --workspace @opencompany/web -- routines-dev.spec.ts
```
