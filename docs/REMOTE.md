# Remote access

FlintTrade is self-hosted. A phone, the web client or another computer
reaches the user's own computer (or, later, a headless server) through one
gateway, over Tailscale first. The gateway is the Rust crate
`crates/remote` (`flinttrade-remote`); the host starts it.

Remote Live trading stays off until an outside security review. From any
remote device, every Live write is refused, whatever the request says.
Reads, Practice and the kill switch work.

## Turning it on

Remote access is off by default: the host listens on loopback only, and
nothing listens for other devices.

1. Install Tailscale on the computer and on the device, signed in to the same
   tailnet. Find the computer's Tailscale address (`tailscale ip -4`).
2. Start the host with that address and a port:

   ```bash
   # macOS / Linux
   export FLINTTRADE_REMOTE_LISTEN=100.101.102.103:5110
   python scripts/ft.py start
   ```

   ```powershell
   # Windows 10/11
   $env:FLINTTRADE_REMOTE_LISTEN = "100.101.102.103:5110"
   python scripts/ft.py start
   ```

   Or pass `--remote-listen 100.101.102.103:5110` to `flinttrade-host`.
   Repeat it (or separate with commas) for the IPv6 address too. A MagicDNS
   name devices may use goes in `--remote-name` (`FLINTTRADE_REMOTE_NAME`).
3. On the computer, make a pairing code: `flinttrade-remote code`. The desk
   will show the same in a window.
4. On the device, send the code and a name for the device to
   `POST /remote/v1/pair`. It gets a credential once; it sends it on every
   request in `X-FlintTrade-Device`.
5. Sign in on the device as on the computer. Pairing alone opens nothing.

`flinttrade-remote devices` lists the paired devices and
`flinttrade-remote revoke <id>` removes one; it gets 401 from then on.

The older way, binding Flask itself to the tailnet address with
`FLINTTRADE_BACKEND_HOST`, has none of these checks: no pairing, no Live
refusal, and the engine's loopback-only routes see a remote address. Use the
gateway instead.

## Where it listens

- Only on the addresses given, and each must be a Tailscale address:
  `100.64.0.0/10` or `fd7a:115c:a1e0::/48`. `0.0.0.0`, `::`, loopback,
  home and office networks and public addresses are refused, and one bad
  address stops the host before anything starts, with the reason.
- It answers only peers with a Tailscale address; any other connection is
  closed unanswered.
- `Host` must be one of its own addresses or a name given with
  `--remote-name`, so a web page elsewhere cannot point a name at it.

## Encryption

Tailscale's own encryption: WireGuard, end to end between the two devices.
This follows what the Unsloth Studio connection already decided (plain
`http` only on private ranges, Tailscale's included). The gateway adds no
certificate of its own and opens no public tunnel or public link.

## Pairing

- The code is 8 characters from Crockford's base-32 alphabet (about 40
  bits), shown as `ABCD-EFGH`. Case, spaces and dashes don't matter, and
  `O`, `I` and `L` read as `0`, `1` and `1`.
- It lasts 5 minutes and works once. Each code takes 5 answers in all; the
  last wrong one voids it. A new code replaces the old one, and
  `flinttrade-remote withdraw` takes it back.
- Each peer address gets 5 pairing answers a minute.
- Only the code's SHA-256 is written down (`<workspace>/remote/pairing.json`).
- Pairing mints a credential, `ftd1.<device id>.<256-bit secret>`. Only its
  SHA-256 is kept (`<workspace>/remote/devices.json`), compared in constant
  time. At most 20 devices are paired at once.
- The folder is 0700 and its files 0600. Every change takes an exclusive
  lock, so a revoke and a pairing at the same moment never undo each other.
- A device that is unknown, revoked, or sends a malformed or second
  credential gets 401 for everything; a peer that keeps trying gets 10 a
  minute, then 429.

## What a remote device may do

Every request through the gateway is remote. It is judged before anything is
passed on, and passed to the host on loopback marked
`X-FlintTrade-Remote: 1` with the device's id in
`X-FlintTrade-Remote-Device`, so the engine can tell as well.

| Request | From a remote device |
|---|---|
| Without a FlintTrade session | Only `POST /v1/auth/login`, `GET /v1/auth/status`, `GET /api/v1/ping` and the web client's own files. Everything else is 401 `remote_sign_in_required`. |
| `X-API-Key` | 401 `remote_api_key_refused`: API keys are for this computer. |
| Two different session tokens | 401 `remote_session_conflict`. |
| Reads (`GET`, `HEAD`) | Passed on. |
| `POST /api/v1/orders/place`, `modify`, `cancel`, `cancel-all`, the Practice sandbox (`/v1/sandbox/*`) and Quick Unlock (`POST /v1/auth/pin`) | Passed on only when every session token says `mode: practice` (and not `live_mode_unlocked`) and any mode in `X-FlintTrade-Mode`, the query or the JSON body says Practice. Anything else, an unreadable mode included, is 403 `remote_live_refused`. |
| `POST /api/v1/safety/kill-switch` (stop everything) | Passed on, in any mode: it only lowers risk. |
| `DELETE /api/v1/safety/kill-switch` (reset) | 403 `remote_live_refused`. |
| `POST /v1/auth/live`, `POST /v1/auth/mode` other than `{"mode": "practice"}` | 403 `remote_live_refused`. The downgrade to Practice passes. |
| Every other write under orders, positions, safety, strategies, Ditto, reconciliation, native accounts and the PIN | 403 `remote_live_refused`. |
| Any other write | 403 `remote_write_refused`. Routes join the allowed list one at a time, after review. |
| The engine's loopback-only families (model control and evaluation, execution sessions, protection grants, the Practice exit feed, the decision model's connection, the local AI runtime, LLM and Telegram settings, service connections, knowledge and learning, admin, security, broker sign-in callbacks and postbacks, first-run setup with the vault) and the host's private link | 403 `remote_local_only`, for every method. Behind the gateway every request reaches the engine from loopback, so these are never passed on. |
| Other methods, connection upgrades | 405 `remote_method_refused`, 403 `remote_upgrade_refused`. |
| A path that could route differently once decoded (an escaped `/`, `\` or `.`, a `.` or `..` segment, an empty segment) | 400 `remote_path_refused`. |

The gateway reads a session token's claims without the key, only to refuse.
A forged Practice claim still fails the engine's own signature check, which
every route makes.

Broker tokens and the vault never pass through: the engine sends no token to
any client, the host's private link (`host-feed-session`) is refused, and
the vault's setup route is local only.

## Limits and headers

- Bodies: 1 MiB (4 KiB for pairing); a larger declared length is refused
  before a byte is read (413 `remote_body_too_large`).
- Each device: 20 requests a second (40 at once) and 10 writes a second, the
  engine's own order limit. Stricter than the engine's 50 a second.
- No CORS: a request whose `Origin` is not the gateway's own, or whose
  `Sec-Fetch-Site` is `cross-site`, is refused, and every
  `Access-Control-*` header is removed from answers.
- Every answer: `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`,
  `Referrer-Policy: no-referrer`, same-origin opener and resource policies,
  the engine's permissions policy, a locked-down content policy where the
  engine sent none, `Cache-Control: no-store` on the API, and no `Server`.
- Dropped before passing on: the device credential, `X-Forwarded-*`,
  `Forwarded`, `X-Real-IP`, the host's private link header and any remote
  mark the client sent itself.
- The gateway writes no log, and no credential, pairing code or session token
  is printed or kept beyond the request.

## Later: a headless server, and how its vault unlocks

Not built. The owner picks one of these first.

On the desktop the vault's master key is the machine-generated key the backend
keeps in `<workspace>/master_password` (owner-only), or one read from a
descriptor (`FLINTTRADE_MASTER_PASSWORD_FD`) or typed at start. A headless
server has no screen and no desktop keychain, and it may restart unattended.
The broker sessions, and with them exits and the kill switch's flatten, need
the vault open.

1. **The key in an owner-only file (today's model).** A service user owns the
   workspace; the key file is 0600 on a disk encrypted at rest.
   - For: restarts unattended; exits and the kill switch work after a crash;
     no new code.
   - Against: anyone with root on the server, or a copy of its disk or
     backups while unlocked, has the vault.
2. **Unlocked by the owner after each start, from a paired device.** The
   server starts with the vault shut; the owner signs in on a paired device
   and sends the passphrase over Tailscale; the key lives in memory only.
   - For: nothing on disk opens the vault; a stolen disk or backup is
     useless.
   - Against: after any restart, broker sessions, exits and the kill
     switch's flatten wait for the owner; the unlock route becomes the most
     valuable target on the network side and a new way in to review.
3. **Sealed to the machine (recommended).** The key is stored as an
   encrypted credential bound to the server's TPM: `systemd-creds` with
   `LoadCredentialEncrypted=` on Linux, DPAPI (machine scope) on a Windows
   server. The service gets it in memory at start; the sealed file opens on
   that machine only.
   - For: restarts unattended, so exits and the kill switch keep working; a
     copied disk or backup cannot open it; nothing new is exposed to the
     network.
   - Against: platform-specific; root on the running server can still read
     it; a TPM reset or new hardware needs the key again from an offline
     recovery copy; a VPS without a TPM falls back to a host key file, no
     better than option 1.

Recommendation: option 3, because a trading server must keep its exits and
kill switch working after an unattended restart, which rules out option 2,
and it keeps the key off any copy of the disk, which option 1 does not.
Where the machine has no TPM, use option 1 only with the owner's explicit
say-so, on an encrypted disk.
