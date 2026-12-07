# Proposal: MobileAgents Agent Gateway (`ma-gateway/1`)

**Status:** Proposed to MobileAgents, 2026-12-06. Not implemented in MobileAgents. The Wearables client side is implemented (`wearables-android/app/src/main/kotlin/com/luci/wearables/router/MobileAgentsRouter.kt`) and unit-tested against a fake gateway.
**Why:** MobileAgents (`com.mobileagents`) exports only its launcher activity, so no other app can hand it a task. Wearables wants to use MobileAgents as a router ([ADR 0003](../adr/0003-wearables-android-app.md)) without MobileAgents taking on any wearable code.

## Shape

A bound service in MobileAgents, using a `Messenger` (no AIDL file to share, no shared library).

```xml
<service
    android:name=".gateway.AgentGatewayService"
    android:exported="true"
    android:permission="com.mobileagents.permission.USE_AGENT_GATEWAY">  <!-- optional, see Security -->
  <intent-filter>
    <action android:name="com.mobileagents.action.BIND_AGENT_GATEWAY" />
  </intent-filter>
</service>
```

Clients bind with `Intent("com.mobileagents.action.BIND_AGENT_GATEWAY").setPackage("com.mobileagents")` and declare the action in `<queries>` (Wearables already does).

Every message carries one UTF-8 JSON string in `Message.data` under the key `"json"`, and sets `replyTo`. Message codes (`what`): `1` HELLO, `2` SUBMIT, `100` REPLY (gateway → client). The client unbinds after each exchange; the gateway must not hold state across bindings except the allow-list.

### HELLO (what = 1)

Request:
```json
{"protocol":"ma-gateway/1","client":"com.luci.wearables","wants":["agent_task","insight"]}
```
Reply (what = 100):
```json
{"protocol":"ma-gateway/1","status":"allowed","version":"0.2.0","capabilities":["agent_task","insight"]}
```
`status` is `allowed`, `pending` (MobileAgents has shown the owner an approval prompt) or `denied`. Capabilities: `insight` (answer a question from a summary), `agent_task` (run it as a MobileAgents task with the owner's usual tool approvals).

### SUBMIT (what = 2)

Request:
```json
{
  "protocol":"ma-gateway/1",
  "kind":"insight",
  "trigger":"manual",
  "system":"You are the assistant for a small wrist-worn sensor …",
  "prompt":"What is the wearer doing right now?\n\nSensor summary (JSON): {…}",
  "summary":{"window_ms":10000,"samples":200,"mean_accel_g":1.0012,"accel_std_g":0.0041,"peak_accel_g":1.0213,"mean_gyro_dps":0.8,"peak_gyro_dps":2.1,"motion":"still","orientation":"faceup","shocks":0},
  "device":"Arduino Nano RP2040 Connect"
}
```
`trigger` is `manual` or `shock` (Wearables auto-forwards a ≥2.5 g shock at most once per 30 s, only when the owner enabled it). Raw samples appear inside `prompt` only if the owner enabled raw sharing in Wearables.

Reply:
```json
{"ok":true,"text":"Looks like you're sitting still…","model":"qwen2.5-1.5b"}
```
or `{"ok":false,"message":"The owner declined this task."}`. Wearables waits up to 2 s for HELLO and 120 s for SUBMIT.

## Security (what MobileAgents should enforce)

1. **Caller identity:** use `Binder.getCallingUid()` / `Message.sendingUid` (API 22+), map it to a package with `PackageManager.getPackagesForUid`, and require it to match `client`.
2. **Owner approval:** the first HELLO from an unknown package returns `pending` and posts an in-app prompt ("Allow Wearables to ask MobileAgents questions?"). Store the allowed package with the SHA-256 of its signing certificate; if the signer changes later, treat it as unknown again.
3. **Scope:** `insight` must not run tools. `agent_task` goes through MobileAgents' existing confirmation/authorization system; nothing the gateway receives can bypass it. No shell, no plugin execution, no file access on behalf of the caller.
4. **Limits:** one in-flight SUBMIT per client, prompt ≤ 16 KB, reply text ≤ 8 KB, and a per-client rate limit.
5. **Optional permission:** a `signature|knownSigner` permission is stronger but couples signing keys; the allow-list above is enough for a personal device.
6. **Revocation:** a Settings entry in MobileAgents lists allowed apps with a Remove button; a removed client gets `denied`.

## How Wearables behaves today

| MobileAgents state | Wearables shows |
|---|---|
| Not installed | "Not installed" |
| Installed, no gateway (today) | "No API yet" and falls through to the next router |
| `pending` / `denied` | "Allow Wearables in MobileAgents" with an **Open MobileAgents** button |
| Signer differs from the pinned one | "Signed by a different key than before"; not used |
| `allowed` | "Ready", capabilities from HELLO |
