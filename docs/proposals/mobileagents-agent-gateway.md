# MobileAgents Agent Gateway (`ma-gateway/1`)

**Status:** Implemented in MobileAgents on branch `feat/agent-gateway` (MobileAgents ADR-014, 2026-12-06), not yet merged there. Wearables uses it through `wearables-android/app/src/main/kotlin/com/luci/wearables/router/MobileAgentsRouter.kt`.
**Why:** Wearables uses MobileAgents as a router ([ADR 0003](../adr/0003-wearables-android-app.md)). MobileAgents holds no wearable code: the gateway is generic, and any app can use it once the owner allows it.

## Shape (as implemented)

| Piece | MobileAgents component |
|---|---|
| Bound service, action `com.mobileagents.action.BIND_AGENT_GATEWAY`, `Messenger` | `AgentGatewayService` (exported; every request checked in `AgentGateway`) |
| Owner approval, action `com.mobileagents.action.REQUEST_GATEWAY_ACCESS` via `startActivityForResult` | `GatewayAccessActivity`: shows the platform's calling package, label and signing-key fingerprint; Allow returns `RESULT_OK` |
| Review and revoke | the same activity opened from the MobileAgents launcher shortcut "Connected apps" (or `MANAGE_GATEWAY_ACCESS`) |

Every message carries one JSON string under `"json"` and a `replyTo`. Codes: `1` HELLO, `2` SUBMIT, `100` REPLY. The client binds per exchange and unbinds afterwards.

```
HELLO  → {"protocol":"ma-gateway/1","client":"com.luci.wearables"}
       ← {"protocol":"ma-gateway/1","status":"allowed","version":"0.1.0","capabilities":["ask"],
          "approval_action":"com.mobileagents.action.REQUEST_GATEWAY_ACCESS"}
SUBMIT → {"protocol":"ma-gateway/1","client":"com.luci.wearables","kind":"ask","prompt":"…","system":"…"}
       ← {"protocol":"ma-gateway/1","ok":true,"text":"…","model":"demo"}
       ← {"protocol":"ma-gateway/1","ok":false,"code":"busy","message":"…"}
```

`status` is `allowed`, `pending` (never decided, or the client's signing key changed) or `denied`. `model` is `demo`, `local:<id>`, `cloud:<profile>` or `modelmistress-router:<id>`, whichever the owner selected in MobileAgents. Error codes: `not_allowed`, `bad_request`, `unsupported`, `too_large`, `busy`, `rate_limited`, `timeout`, `failed`; Wearables retries the next router on `busy`, `rate_limited`, `timeout` and `failed`.

Wearables sends only the generic fields; the motion summary travels inside `prompt`.

## Security (as implemented)

1. **Caller identity:** `Message.sendingUid` → `PackageManager.getPackagesForUid`; `client` must be one of them.
2. **Owner approval:** bound to the SHA-256 of the client's signing certificate at approval time; a different signer is `pending` again.
3. **Scope:** `ask` only: one user turn, answered by the selected model through MobileAgents' `LlmProvider` with **no tools**, no chats, projects, files or memory, and nothing written to the owner's chats.
4. **Limits:** one request in flight per app, 20 per minute, prompt ≤ 16,000 chars, system ≤ 4,000, request ≤ 32 KB, reply ≤ 8,000 chars, 110 s timeout.
5. **Tapjacking:** the approval screen ignores touches through overlays.
6. **Revocation:** "Connected apps" lists decisions with Remove.

## How Wearables behaves

| MobileAgents state | Wearables shows |
|---|---|
| Not installed | "Not installed" |
| Installed, no gateway (older builds) | "No API yet"; falls through |
| `pending` / `denied` | "Needs pairing" with **Allow in MobileAgents** (opens the approval screen; nothing to type) |
| Signer differs from the pinned one | "Signed by a different key than before"; not used |
| `allowed` | "Ready"; used for questions and "Hand to an agent" |
