# Script history browser qualification

Run the [Routines and developer tools Playwright spec](../../clients/web/e2e/routines-dev.spec.ts)
to exercise preserved script history against the SPA and v1. Follow the
[fixture setup](../../clients/web/README.md#verify) and select the spec with
`npm run e2e --workspace @opencompany/web -- routines-dev.spec.ts`.
`MrubyScriptHistoryTest` additionally checks cursor paging, exact source
preservation and workspace isolation through the API.

## Historical fixture

The retired browser fixture intercepted the old UI's API calls and ran its
built assets in isolation. Its 2026-09-08 results describe that implementation.

Verified on 2026-09-08: initial history requests contain metadata only; inspection
preserves exact source whitespace and escapes HTML; loading requires an explicit
button and closes the dialog; pagination advances; dark mode applies; none of
these actions issue an automation save/run request. Manual inspection also
confirmed that the selected body appears in the editor and the dark-mode source
dialog remains readable.
