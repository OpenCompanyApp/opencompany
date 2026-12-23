# Deep links

Every link the web client and the server produce. Paths are relative to the SPA mount, except the server entry
URLs named as such. The API decides whether the reader may see the object. `clients/web/e2e/deep-links.spec.ts`
covers these routes.

## Web client

| Producer | Target |
| --- | --- |
| Command palette workspace search, channel | `/w/:ws/chat?channel=:id` |
| Command palette workspace search, message | `/w/:ws/chat?channel=:channel&message=:id`. Chat scrolls to the matching message, paging backwards if necessary. |
| Command palette workspace search, document | `/w/:ws/docs?document=:id`. The tree uses the same query when the user selects a document or folder. |
| Command palette workspace search, task | `/w/:ws/tasks/:id` |
| Command palette workspace search, human | `/w/:ws/profile/:id` |
| Command palette workspace search, agent and agent shortcuts, agent rail, organization chart, manager/report links, Lists assignee, collaborator and comment author links | `/w/:ws/agent/:id` |
| Shell, palette, user menu and keyboard shortcuts | Selected workspace root, named area landing, own profile, or create-workspace page. New channel and New Document use the one-shot `action` query on Chat and Docs. |
| Agent and person profiles, Send Message | `/w/:ws/chat?dm=:person`, resolved to `chat?channel=:id`. Chat also accepts `agent=:id` as an agent-only alias. |
| Chat task, approval and runtime cards | `/w/:ws/tasks/:id` or `/w/:ws/approvals/:id` |
| Tasks and child-task rows, approval list, Activity subject rows, routine-run task links | Path detail for task, approval or agent, or `chat?channel=:id` for a channel subject. |
| Task detail cross-links | Agent detail, `/w/:ws/routines/:id/edit`, or `chat?channel=:id`. |
| Developer Tools, Code Console and routine editor shortcuts | Named area or tool landing. Code execution detail opens Code Console with a session-local draft. Tool connection management links to Integrations. |
| Tables and routine lists | `/w/:ws/tables/:id`, `/w/:ws/routines/:id/edit`, or `/w/:ws/routines/create`. |
| Account notifications | `action_url` is an optional value from the producer. The web client has no inbox that shows it yet. |
| Attachments, file downloads, storage media, calendar export and subscriptions | Download or feed URLs. These return content or redirect to an authorized download and have no SPA object-selection parameter. |
| Login and invitation prompts | Login with a validated local `redirect`, or the explicit workspace/invitation route. |

## Server and Telegram

| Producer | Target |
| --- | --- |
| Telegram webhook task follow-up and task notification buttons | Absolute workspace task detail from `SpaLinks`. |
| Telegram routine cards | Absolute workspace routine edit detail from `SpaLinks`. |
| Telegram digest buttons | Approvals, `/w/:ws/tasks?status=failed`, workspace root (Chat landing), and Integrations from `SpaLinks`. |
| Telegram bot commands and configured menu button | The configured HTTPS Mini App URL. A configured legacy `/telegram/mini-app` mount is rewritten through `SpaLinks`; its parameters and fragment are preserved. |
| Mini App entry and in-panel selection | `/telegram/mini-app?workspace_id=:id&panel=:panel&target_id=:id` under the SPA mount. The signed launch fragment remains intact when the selection changes. |
| Mini App Open in web | Workspace task detail, approval detail, Docs with `document=:id`, or routine edit detail. The panel payload contains a same-origin path from `SpaLinks`. |
| Telegram bot `/link` | Signed server `GET /telegram/link/{token}`, then workspace Integrations from `SpaLinks` with `linked=1` or a stable `link_error` code. The server validates the signature and workspace membership before claiming the token. |
| Password reset email | `/reset-password/:token?email=…`. The reset action validates the token and shows the API's error for invalid tokens. |
| Email verification mail | Signed server `GET /email/verify/{id}/{hash}`, then `/?verified=1`. The SPA refreshes the session before navigating to the account's landing page. |
| Device sign-in response | `/device`, or `/device#XXXX-XXXX` with the code filled in. The browser keeps the part after `#` to itself, so the code stays out of access logs. The person still has to approve. |
| Workspace invitation email and create-invitation response | `/invite/:token`. The invitation API owns token validity and the page has an unavailable state. |

## Compatibility redirects

- Historical workspace root and `/dashboard` land in Chat. `/w/:ws/messages` opens Chat,
  and `/w/:ws/messages/:id` resolves the recipient through `chat?dm=:id`.
- Legacy `/w/:ws/…` area and detail paths keep their paths and query parameters under
  the SPA mount. This covers Chat, Docs, Files, Calendar, Tasks, Task Analytics, Activity,
  Approvals, Routines, Tables, Lists, Organization, Agent, Profile, Settings, Integrations
  and Developer Tools. The legacy person route sends agents to the Agent route.
- The legacy Mini App entry redirects to the mounted Mini App entry. The browser
  carries the fragment across the redirect and the server preserves the query string.
