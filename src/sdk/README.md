# CE API client (TypeScript, v1)

A dependency-free client for the Communication Engine's versioned public
API (Phase 14, `communication-engine/docs/architecture/adr/0040-public-api-gateway-and-sdk.md`).
It talks to a gateway over one WebSocket; the Talktual bridge serves one at
`ws://127.0.0.1:8091/api/v1`.

```ts
import { CeApiClient, CeApiError } from './sdk';

const api = await CeApiClient.connect('ws://127.0.0.1:8091', { project: 'local' });

const { result: info } = await api.info();            // version, catalog, limits, auth
const created = await api.createSession();            // idempotency key generated
const stream = await api.openStream(created.result.session, {
  includeContent: true,                                // transcripts need content:read
  window: 64,                                          // at most 64 items in flight
  onItem: (item) => console.log(item.seq, item.item, item.item === 'event' && item.event.kind),
});

// Safe retry of a keyed write: send the same key again.
try {
  await api.closeSession(created.result.session, { idempotencyKey: 'close-1' });
} catch (e) {
  if (e instanceof CeApiError && e.retryable) {
    await api.closeSession(created.result.session, { idempotencyKey: 'close-1' }); // replayed, not run twice
  }
}
```

## Rules the client follows

* **Typed errors.** Every refusal is a `CeApiError` with `category` (one
  of thirteen), a stable `code`, `retryable`, `details` and the server's
  `correlationId`. Failures on the client side (timeout, closed socket,
  invalid key) use the same categories with `client.*` or `transport.*`
  codes.
* **No hidden retries.** The client never re-sends a request. A timeout
  means "no answer yet", not "failed": the request may have completed. Keyed
  writes (`sessions.create`, `sessions.close`, `credentials.revoke`) return
  the key they used (`reply.idempotencyKey`), so you can retry with it
  safely; other writes are not keyed, and retrying them is your call.
* **Streams** deliver items in order and at most once. The client keeps
  the cursor (`stream.cursor`), drops repeats (`stream.duplicates`),
  records ranges the server reports as skipped (`stream.skipped`), grants
  credit as items are consumed, and stops after the terminal `end` item.
  After a reconnect, `resumeStream({ id, session, cursor })` continues
  from the cursor.

## What the bridge offers today

* The local principal on loopback (project `local`, every scope).
* No API keys: they need an approved hashing library (owner item A-5), so
  `credentials.*` and `auth.authenticate` answer `credentials.unavailable`.
* No quotas, rates or prices (owner item A-6): `usage.summary` reports
  `pricing: null`.
* The Engine Lab's recognitions appear in `sessions.list` with
  `origin: "host"`: you can follow them, not close them.

## Tests

`ceApi.test.ts` replays a real exchange recorded from the bridge
(`__fixtures__/bridge-api-session.jsonl`, written by the bridge test
`the_api_runs_a_session_and_follows_a_lab_recognition` with
`BRIDGE_API_SAMPLE_OUT` set) and covers errors, keys, timeouts, dropped
connections, credit, duplicates and resume.
