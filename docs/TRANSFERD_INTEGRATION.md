# Transferd and TransferDaemon integration

Checked on 2026-12-04 against the local clones (`X:\Projects\Transferd` at `306eadc` with uncommitted work, and `X:\Projects\TransferDaemon`) and against GitHub `LoopyLuci/TransferDaemon` main.

## What exists

| System | What it is | Control surface Studio can use |
|---|---|---|
| **TransferDaemon** (`LoopyLuci/TransferDaemon`) | The messaging and file-transfer daemon (`transferd`), with gRPC (`transferd.proto`) and the overlay node | **Control hub** on `127.0.0.1:50060`: `POST /v1/call/<operation>`, bearer token from `control.json` (`%LOCALAPPDATA%\transferdaemon\`, `~/.local/share/transferdaemon/`, `~/Library/Application Support/transferdaemon/`, or `$TRANSFERD_DATA_DIR/transferdaemon/`). Requests with a browser `Origin` are refused, and mutating calls are audited. See its `docs/CONTROL.md`. |
| **Transferd** (`LoopyLuci/Transferd`) | The overlay protocol (Rust crates) and its Python GUI node | **No longer docs-only.** The GUI node implements invites (`make_invite`/`dial_invite`), peer requests and `send_file` in-process. Its only external surface is a status bridge (`GET /v1/status`, `studio-bridge.json`), and that bridge is **uncommitted local work** in `X:\Projects\Transferd` (`gui/transferd_gui/backend/studio_bridge.py`), not on GitHub. |

The wire protocol (identity, tunnel, relays, `tdov2:` invites) is specified in TransferDaemon `docs/PROTOCOL.md`. Version 1 invites (`tdov1:`) are refused.

## What Studio now does

- **Transferd status** (unchanged): reads the Transferd GUI's status bridge.
- **TransferDaemon** (new, `src-tauri/src/transferdaemon.rs` and `src/TransferDaemonPanel.tsx`), using a fixed list of hub operations:
  - Reads: `account.get_public_key_hex`, `contacts.get_contacts`, `transfers.get_transfers` and `contacts.get_safety_number`.
  - Pairing:
    - Contact pairing uses `contacts.add_contact` with the peer's hex public key, and the user then compares the safety number out of band.
    - Overlay pairing uses `overlay.invite_create` (lifetime 30 s to 24 h; the UI offers 5 min, 10 min or 1 h) and `overlay.invite_accept` (`tdov2:` only, at most 4 KB).
  - Revocation: `contacts.remove_contact`.
  - Transfers: `transfers.send_file` (absolute path to a regular file, 1 byte to 64 GiB) and `transfers.cancel_transfer`.
  - Every change, and invite creation, is prepared natively and sent only after a single-use confirmation that expires after 2 minutes. The hub token never reaches the webview, and replies are reduced to the fields the UI shows.
- Tests: loopback/token validation, control-file parsing (the token never appears in errors), proto-JSON projection, action validation, confirmation expiry, and a mock hub checking the request path, bearer auth and the absence of `Origin`.

## Gaps and stubs

1. **Validated against a running daemon on 2026-12-06.** The `TransferDaemon_Daemon` scheduled task was pointed at the newer `%LOCALAPPDATA%\transferdaemon\bin\transferd.exe` (control hub on `127.0.0.1:50060`) from Studio → Services, after exporting the previous task XML. Integrations → TransferDaemon connected: identity, 1 contact, and existing transfers listed. File send to real contacts was not tested. A live invite/accept between two machines is still outstanding.
2. **Transferd GUI node control.** Invites, peer requests and file sends exist only inside the Transferd GUI process. Studio can't drive them until the bridge offers authenticated, confirmed endpoints (for example `POST /v1/invite`, `/v1/invite/accept`, `/v1/send`, `/v1/requests/<id>/accept`). That change belongs in the Transferd repo, whose local worktree has uncommitted bridge work, so it was not touched from here.
3. **Pause and resume transfers, contact rename, block, and set address** are available in the hub but not exposed yet. They're straightforward additions using the same confirmation path.
4. **Settings** (`settings.*`, relays, overlay service exposure) are intentionally not exposed.
5. **Streaming progress.** Transfers refresh when the user clicks Refresh. `transfers.get_transfers` is cheap, so polling or `telemetry.stream_telemetry` could be added.
6. **Wearable/board pairing through Transferd** is separate from app-to-app pairing and is not implemented (see ADR 0002).
