# Proposal: small ModelMistress additions for router clients

**Status:** Proposed, 2026-12-06. Nothing here is required: Wearables works with ModelMistress as it is today (PAIR activity + loopback HTTP). These would remove the remaining manual steps.

What ModelMistress already gives router clients (verified in the source, unchanged):

- `com.modelmistress.router.action.PAIR` on the exported `PairActivity` of `com.modelmistress.router`; the owner taps Allow; the result carries `com.modelmistress.router.extra.BASE_URL` and `…extra.API_KEY`; deny returns `RESULT_CANCELED`.
- `GET /v1/health` (no auth), `GET /v1/models`, `POST /v1/chat/completions` (bearer; `stream` defaults to false; tools are rejected), and `/mm/v1/*`.

Gaps and the proposed fix:

1. **Starting the server.** `ServerService` is `exported=false`, so a client that finds the server down can only tell the owner to open ModelMistress. Proposal: an exported `com.modelmistress.router.action.ENSURE_RUNNING` activity (no UI if already running and the caller is paired; otherwise the same Allow screen), returning `RESULT_OK` once `/v1/health` answers.
2. **Key rotation.** A client learns about a rotated key only from a 401. Proposal: include `keyId` (a short hash of the current key) in the PAIR result and in `/mm/v1/capabilities`, so clients can re-pair before a request fails.
3. **Per-client revocation.** Today all paired clients share one key. Proposal: issue a key per calling package (the PAIR activity can read `getCallingPackage()`), list them in ModelMistress settings, and allow revoking one.
4. **Model hint.** `/v1/chat/completions` accepts an optional model; a `/mm/v1/capabilities` field `defaultChatModel` would let small clients show which model will answer.

Wearables treats each of these as optional and feature-detects them.
