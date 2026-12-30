# MinOS Key Protection, Consent, Fleet Console and Recovery

**Status:** updated 2026-12-25. The key service (`uxp-keyd`), system-isolated `uxp-agent`,
in-session graphical consent dialog (`uxp-consent-dialog` across COSMIC and AgentShell), and the
`Ctrl+Alt+Shift+Esc` Fleet Diagnostic & Recovery Console (`uxp-approve-screen`) are built;
[section 11](#11-order-of-work) tracks remaining vault and PCR-11 milestones.

## 1. Where MinOS stands today

| Item | Today | Target |
|---|---|---|
| UXP device key | `uxp-keyd` (`User = uxp-key`), sealed by TPM 2.0 PCR 7 + user login secret | add publisher-signed PCR 11 binding (section 5) |
| `uxp-agent` | its own system user (`uxp-agent`, UID 891, `ProtectHome=yes`) + zero-key `session-helper` | done |
| Interactive consent & pairing | GNOME-style Wayland confirmation dialog (`uxp-consent-dialog`) in both COSMIC and AgentShell | add `minos-sandbox` UID/Wayland confinement for agent harness PTYs |
| `Ctrl+Alt+Shift+Esc` (`SecureAttentionKey`) | out-of-band VT12 Fleet Diagnostic & Recovery Console (`uxp-approve-screen`) | add hardware power-button chord trigger for keyboardless tablets |
| Disk recovery key | `0600` root-only `hardware-vault.json` (revealable on VT12 only with an unlocked active session and its password), escrowed to `home/.vault` | encrypted `recovery` item in the UXP vault; no plaintext copy |
| TPM sealing | PCR 7 only: any image signed by this machine's own key unlocks the disk | also needs a system image approved by the publisher |
| OS release signature | ML-DSA-65, dedicated publisher key on the publishing host | ML-DSA-65 and SLH-DSA, key offline |
| AI provider API keys | `~/.config/minos/agent.json` (launcher) and `agent-credentials/<harness>.env` | a `service` item, used through a broker |

**What a computer needs.** MinOS needs a **TPM 2.0** and **Secure Boot** with the machine's own
keys. There is no option to do without. Without Secure Boot nothing vouches for the system that
starts, and a modified one could record passwords and PINs as they are typed.

| When | Without a TPM 2.0 or Secure Boot |
|---|---|
| Installing | `minos-install` stops before it touches the disk. The firmware has to be in Setup Mode, so that the machine's own keys can be enrolled |
| First start | the disk must be sealed to the TPM before anyone can set up the machine; if that fails, it says why and tries again at the next start |
| Every start | the initrd stops before unlocking the disk, says what is wrong, and opens the firmware settings |
| Key service | does not start |

The check at every start is a help for the user, not the protection: a modified system could leave
it out. What stops that one is the TPM, which releases nothing to it. The rescue image is exempt,
because it exists to repair such a machine, and it always asks for the recovery key. A virtual
machine needs a virtual TPM and Secure Boot firmware, and trusts its host.

## 2. Key service

`uxp-keyd.service` is a **system** service, not a user service. It is `crates/keyd` in the UXP
repository's `uxp-fabric-node`, and `nixos/modules/key-service.nix` here.

- It runs as its own system user `uxp-key`, for all users of the computer, and keeps their keys
  apart. `uxp-agent` is to run as `uxp-agent-<user>`. Programs of the user, including AI harnesses,
  are a different identity and cannot read either one's memory, files or debugging interfaces.
- Its unit uses at least: `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateNetwork=yes`,
  `PrivateTmp=yes`, `NoNewPrivileges=yes`, `MemorySwapMax=0`, `LimitCORE=0`,
  `RestrictAddressFamilies=AF_UNIX`, an empty `CapabilityBoundingSet=`, and `DeviceAllow=`
  for the TPM only. Its memory is locked with `mlockall`.
- Everyone may connect to its socket. `SO_PEERCRED` tells it who is calling, and only the agent
  gets signatures. The user's own programs can read the status and the record of what was signed,
  and can open the approval screen to set or change the PIN.
- State is in `/var/lib/uxp-key/<uid>`, mode `0700`, and never in the user's home. On an installed
  system it is outside `persist/`, so that going back to an older system does not bring back an old
  PIN.
- It signs only what it builds or understands: the TLS 1.3 handshake, the proof for enrolling,
  tokens of at most 30 days, and membership changes. For a change it checks the membership log
  itself, takes the device's name from there, and shows both on the approval screen. It refuses
  tokens for running programs or controlling the desktop until it can ask for that consent itself.

**Moving the agent.** The agent needs the user's clipboard, notifications and files. It
keeps a small helper in the user's session for these. The helper holds no keys, and the
agent treats it as an ordinary program of the user.

**Tested** on 2026-12-23 in a virtual machine with a software TPM and the real approval screen, by
the flake check `key-service`:

- The user's programs cannot read the service's files or memory, stop it, open the TPM, send
  requests to the approval screen, or get a signature. Root is refused a signature as well.
- Setting a PIN, and approving a change after a wrong and then the right PIN, work on the screen.
  Since 2026-12-30 the test uses the dialog of section 4.2, where the PIN is asked for now.
- After ten wrong PINs the right one does not work either, and the TPM refuses to let root reset the
  count. The device key, and unlocking at login, go on working.
- Logging out locks the keys. With a different PCR 7 the TPM releases nothing.

`minos-update` checks with Secure Boot really on that the service runs on an installed system, and
that its keys survive an update.

**Status (2026-12-23):** `uxp-agent` now runs as its own system user (`uxp-agent`, `uxp-agent@<uid>.service`)
paired with a zero-key `session-helper` in the user's session, delegates signing to `uxp-keyd`
with zero private keys in `agent-state.json`, `MembershipLog` verifies and gossips separate
`AdminSet.admin_pubkey` keys across peers, and `minos.keyService.enable` is on by default on
bare-metal MinOS.

## 3. Storing the keys

MinOS runs on hardware we do not choose. The key service looks at what is there and picks:

| Hardware | Level | Device and background vault keys | Admin and vault keys |
|---|---|---|---|
| TPM that offers ML-DSA-65 and ML-KEM-768 (version 1.85) | 1 | made in the TPM | made in the TPM, used with a PIN |
| any other TPM 2.0 | 2 | TPM secret **and** login secret | TPM secret **and** PIN or security key |

We know of no shipping TPM in the first row, so expect the second.

- **TPM secret:** released only by this TPM to an approved system (section 5). The service
  asks for it once, early in the start.
- **Login secret:** 32 random bytes inside the user's encrypted home, passed to the service at
  login. A stolen device that starts but is never logged in to gives up nothing.
- **PIN:** a separate TPM object, released only for the right PIN **and** an approved system.
  The TPM allows ten wrong PINs, and forgets one every two hours. The service sets this the first
  time and locks it with a random password that it throws away, so not even root can reset the
  count. If another system locked it before, the service accepts a limit of up to 32 tries with at
  least half an hour each, and otherwise asks the user to clear the TPM.
- **Security key:** any FIDO2 key with `hmac-secret`, which includes current YubiKeys.
- At logout and suspend the service wipes keys as the UXP chapter requires.

The TPM is asked each time a user logs in, not once at the start, until the phases of section 5
exist. All sealed objects depend on PCR 7, so a firmware update that changes the Secure Boot keys
or their block list makes them unusable. The computer is then enrolled again as a new device.

## 4. Graphical Consent Dialog & Re-Assessed Threat Model

### 4.1 Threat Model Re-Assessment: Display Hijack Equivalence

Earlier designs routed every sensitive UXP consent and key approval to a separate virtual terminal
(`VT12` via `Ctrl+Alt+Shift+Esc`) guarded by an anti-phishing phrase. Re-assessing the desktop
threat boundary shows why an in-session GNOME/polkit-style confirmation modal is the right model
when the user is in a graphical session:

1. **Unconfined display hijack implies session compromise.** Any software running in the user's
   active session with enough privilege to hijack the main Wayland compositor (`cosmic-comp`),
   draw spoofing overlays across the screen, capture display buffers, or inject synthetic input
   already runs unconfined under the user's UID—meaning it can already read the unlocked `$HOME`,
   session sockets, browser/SSH state, and user secrets directly. An extra VT switch and secret
   phrase ceremony cannot protect user secrets from an attacker who already controls the active
   user session, while severely degrading daily usability (especially on touch tablets without a
   hardware keyboard for `Ctrl+Alt+Shift+Esc`).
2. **Confined workloads cannot spoof or drive the dialog.** Sandboxed applications (Flatpak,
   `minos-sandbox` `bubblewrap` + `pasta` containers, and origin-isolated SEP-1865
   `*.views.localhost` iframes in AgentShell) do not have raw Wayland screen-capture, global
   surface-overlay, input-injection, or `/run/uxp-approve/session.sock` access.
3. **Hardware & UID key isolation still holds.** Keeping `uxp-keyd` (`User = uxp-key`) and
   `uxp-agent@<uid>` (`User = uxp-agent`) in dedicated system accounts (`ProtectHome=yes`,
   `mlockall`, `/dev/tpmrm0` restricted to `uxp-key`) ensures that even an unconfined user-UID
   process **cannot extract raw `ML-DSA-65` private keys** for offline cloning, cannot use keys
   after logout or `luksSuspend` sleep, and cannot mint tokens outside `uxp-keyd`'s enforced
   capability bounds (`depth = 0` non-delegable consent, `<= 30` days expiry, recorded in
   `/var/lib/uxp-key/<uid>/history`).
4. **Remaining gap & next step.** Unconfined AI harness shells/PTYs running directly under the
   user's UID remain inside the user's session trust boundary (`system-architecture.md` §6); moving
   harness PTY execution into `minos-sandbox` closes access to both `$WAYLAND_DISPLAY` input
   injection and `/run/uxp-approve/session.sock`.

### 4.2 Unified GNOME-Style Consent Dialog (COSMIC & AgentShell)

Both **COSMIC** (`cosmic-session.target`) and **AgentShell** (`minos-agentshell-session.target`)
run on `cosmic-comp` Wayland and bind to `graphical-session.target`. A single pure-Rust
`libcosmic` confirmation agent serves both desktops identically:

- `uxp-consent-agent.service` (`uxp-approve consent-agent`) runs idle in the user's graphical
  session with zero open windows and ~0% CPU until a prompt arrives on either:
  - `/run/uxp-approve/session.sock` (`SO_PEERCRED`-verified per-UID socket on `uxp-approve-broker`
    for `uxp-keyd` `Ask::Confirm`, `Ask::Pin`, and `Ask::NewPin` requests), or
  - `uxp-agent`'s control socket (`pending_consents`, `pending_quick_starts`, `pending_enrols`,
    and `active_join` 6-digit SAS code confirmations).
- When a prompt arrives, it opens `uxp-consent-dialog`: a centered GNOME-style confirmation dialog
  showing the requesting device's alias and short key-hash ID, the plain-language capability
  requested (e.g. *View your screen*, *Use your microphone*, *Run commands*), duration, optional
  SAS pairing code, and touch-friendly **Deny** / **Allow** actions (plus a touch numeric keypad
  whenever an optional `uxp-keyd` admin PIN is requested).
- **Accidental-approval guards:**
  - **800 ms settle timer** on every newly shown or changed prompt so a popup appearing mid-click
    or mid-tap never accepts an unintended press.
  - **Pointer/touch-only primary approval (`on_press_down`)**: pressing `Enter` while typing in a
    terminal or chat window never triggers **Allow**; `Escape` safely dismisses/defers.
  - **Single-click consent flow**: sensitive-service consent (`consent-sign` in `uxp-keyd`) uses
    `Ask::Confirm` signed by the unlocked device key (no mandatory admin PIN prerequisite), and an
    approval clicked in `uxp-consent-dialog` pre-authorizes the matching `uxp-keyd` `Ask::Confirm`
    in one step so the user is never prompted twice.

### 4.3 Out-of-Band Fleet Diagnostic & Recovery Console (`Ctrl+Alt+Shift+Esc`)

The dedicated `SecureAttentionKey` session on `VT12` (`uxp-approve-screen.service` running inside
XWayland-free `cage` with `WLR_RENDERER=pixman`, kernel `VT_LOCKSWITCH`, and root-only `0600`
`/dev/dri/card*`) is preserved and repurposed as the **MinOS Fleet Diagnostic & Recovery Console**:

- Opens reliably on `Ctrl+Alt+Shift+Esc` from COSMIC, AgentShell, a wedged desktop session, or the
  `cosmic-greeter` login screen, and returns cleanly on `Esc`.
- Queries `/run/uxp-approve/ops.sock` (`uxp-approve-ops.service`, mode `0660 root:uxp-approve`,
  `SO_PEERCRED`-restricted to system UIDs `< 1000` so normal user programs cannot call it) to
  display four live operational views:
  1. **Deployment & Boot Integrity**: booted generation, root EROFS CID, staged OTA generation,
     rollback target (`state-generation.json`), `boot-complete.target` blessing state, and recorded
     boot failure logs.
  2. **Machine, Hardware Security & Network**: machine ID, Secure Boot custom key posture, TPM 2.0
     PCR 7 seal state, vault escrow state, CPU/load, memory, `/mnt/state` XFS capacity, and active
     IPv4/IPv6 network interfaces.
  3. **UXP Fabric & Core Services**: node alias/device ID, fabric ID, QUIC listen endpoint,
     `uxp-keyd` posture, paired peers with live online/RTT telemetry, and systemd service health.
  4. **Recovery & Fleet Maintenance**, in three levels:

     | Level | Actions | Asks for |
     |---|---|---|
     | routine | Check & Stage OTA Update | nothing |
     | disruptive | Restart UXP Services | confirmation |
     | destructive | Escrow Vault & Reseal TPM2, Restart Graphical Session, Reboot Machine, Reboot to UEFI Firmware | confirmation and the user's password |

     **Restart Graphical Session** ends the session, by force if it does not react, and always
     restarts `greetd`, so a broken session can be left for another one.
- **Password.** `uxp-approve-ops` checks it as root, through the PAM service
  `uxp-approve-verify`, before it acts; the console only passes it on. It is the password of the
  user logged in on `seat0`, else of the account made at setup. Five wrong ones block further
  tries for a minute. Before setup there is no account, and confirmation is enough. If there
  should be an account but none is found, nothing destructive runs.
- **Limited view.** While the session is locked or nobody is logged in, `uxp-approve-ops` leaves
  out the logged-in user, the owner's name and contact details, peers, addresses and IDs. OS, boot
  and service state stay visible, and so do the organization and asset tag, so that a lost device
  can be returned. **Show Details** (`U`) asks for the password and shows the rest to that console
  only, for at most 15 minutes. A session counts as locked if logind says so or if
  `cosmic-greeter` has its lock file in the user's runtime directory, because it does not set
  `LockedHint`. Another lock screen must do one of the two.
- **Personal / Managed by …** in the header comes from the owner record, so it is as unverified as
  that is. Personal devices have no owner card.
- **Reveal LUKS2 Recovery Key** needs the same password and an active, unlocked session on
  `seat0`, so a locked screen or the login greeter never exposes the key.
- **QR codes.** *This Device* holds plain text: versions, IDs, security state, failed units and
  addresses, no secrets. *Assigned Owner* holds a vCard.
- **Assigned owner**, for managed fleets: `uxp-approve assign-owner --name … --email …
  --organization … --asset-tag …` (root) writes `/mnt/state/assigned-owner.json`, which rollbacks
  leave alone. Planned: written at UXP enterprise enrollment and signed by the fabric. Until then
  it is information only, and nothing may rely on it for access.
- **Input.** Everything works with the keyboard alone (Tab or arrows, Enter or Space, `D`, `O`,
  `R`, `U`, `1`–`6`, Esc). With a touchscreen, controls grow and the password prompt has its own
  on-screen keyboard (US layout, ASCII). Opening the console still needs a keyboard.

## 5. Tying the TPM to an approved system

PCR 7 records which keys Secure Boot trusts, not which system started. The machine's own
`db.key` is on its disk so that updates can be signed locally. Someone with full control of
the running system can therefore sign a modified system that still unlocks the disk.

The target policy needs **both**:

- **PCR 7**, as today; and
- **PCR 11**, which records the content of the unified kernel image, matched against a value
  **signed by the publisher**. The signature is made with the release, offline, and shipped in
  the image's `.pcrsig` section. The TPM checks it against the publisher's PCR key, fixed
  when sealing.

Signing the image locally with `db.key` does not change PCR 11, so the present update path
stays. A locally modified image has no valid signature and gets nothing from the TPM.

- **Phases.** PCR 11 also changes as the system starts. The disk key is released only in the
  initrd phase, and the key service's TPM secret only until the system is up. Later code
  cannot ask the TPM for either again, even as root. The PIN object is the exception, since
  it is needed at any time: root could try PINs, and is held back by the TPM's limit.
- **Old images.** A publisher signature stays valid for ever, so an old system with a known
  flaw could still unseal. A TPM counter that each release may raise is planned. Until it
  exists, this remains a gap.
- **Algorithm.** TPMs and Secure Boot check these signatures with RSA or elliptic curves. This
  is the one place where the design depends on classical algorithms, and the hardware gives
  no choice. RSA-3072 or larger is preferred where the TPM supports it. The signature
  protects against a modified system at boot. It does not protect recorded data.
- **Rescue image.** It is never approved, and always asks for the recovery key.

## 6. Disk recovery key

**Making and storing it**

1. The installer makes the key on the device and shows it once, for the user to write down.
2. On pairing, `uxp-boot` passes it to the key service's `vault-seal`, as class `recovery`,
   subject this device, policy `two-device` if the fabric has two devices that can approve,
   else `presence`.
3. When another device confirms that it stores the item, `uxp-boot` deletes
   `luks_recovery_key` from `hardware-vault.json`. The rest of that file is not secret.
4. If nothing confirms it, the key stays, and the desktop shows *Recovery not set up*.

**Using it.** The user opens the item on an admin device, or with the recovery kit, and
types it on the locked device. The device then replaces it at the next start.

**Replacing it.** The disk's key slots allow old and new keys side by side:

1. add a new key slot and test that it opens the disk;
2. write the new vault revision and wait for another device to confirm it;
3. remove the old slot;
4. record it. A power cut at any point leaves at least one key that works and is stored.

Replacement happens after use, after a device that could open it is removed, and **once for every device that
has already copied its key to `home/.vault`**. Deleting those copies is not enough, since
replicas and stores may keep them.

The recovery key of the user's encrypted home is handled the same way, as a second item.

## 7. What the home directory replicates

MinOS will replicate the whole home directory by exclusion. The UXP rules are in Profile-F,
*What `home/` must not replicate*. The MinOS list is a read-only file in the system image:

| Never, no override | Excluded by default |
|---|---|
| `~/.config/uxp/`, `~/.local/share/uxp/` | `~/.ssh/` except `config`, `known_hosts` and `*.pub` |
| the login secret of section 3 | `~/.gnupg/`, `~/.local/share/keyrings/`, `~/.pki/` |
| `~/.vault` | `~/.mozilla/`, `~/.config/chromium/`, `~/.config/google-chrome/` and similar |
| recovery kit files | `~/.aws/`, `~/.config/gcloud/`, `~/.kube/`, `~/.docker/config.json`, `~/.netrc`, `~/.config/gh/` |
| | `~/.config/minos/agent.json` and `agent-credentials/`, until the keys have moved to the vault |
| | `~/.cache/`, `~/.local/state/`, containers, virtual machines, `node_modules/`, `target/` |

- Users may add exclusions, and may include something from the right-hand column after a
  warning that every device in the fabric will be able to read it.
- Firefox data moves with Firefox Sync, and passwords with a password manager. A live browser
  profile must not be copied between running devices.
- SSH keys are made per device. `ssh-tpm-agent` or a security key is preferred.

## 8. AI provider keys

The API key is a `service` item, with `minosd` as its consumer. A broker run by the key
service's user adds it to requests to that provider's hosts and to no others. Harnesses and
agents talk to the broker and never see the key. The user chooses `unattended` if agents
should work while nobody is there, and can set a spending limit with the provider.

## 9. Release signing key

- The publisher key is a composite of ML-DSA-65 and SLH-DSA-SHA2-192s, as for the fabric root.
  The PCR key of section 5 is kept with it.
- Both live on an offline machine or an encrypted USB drive, apart from the fabric's recovery
  kit, and never in the vault. A release is built on the network, and its small manifest is
  carried over, signed, and carried back.
- The current key has been in a plain file, so it is replaced. Installed devices learn the
  new one through a release signed with the old, or by reinstalling.

## 10. What remains possible

- With full control of the running system, an attacker can copy the keys of a logged-in user
  from memory. Such a device must be revoked and enrolled again, not only cleaned.
- They can also keep using the disk while it is unlocked.
- Firmware below Secure Boot, and tampering with the TPM's bus on boards with a separate chip,
  are out of scope. Encrypted TPM sessions help against reading the bus.

## 11. Order of work

MinOS is the first platform. The core of the key service is portable Rust, and other systems
add their own key store and approver later.

| Step | Depends on | Done when |
|---|---|---|
| Stop writing `home/.vault`; exclusion list | – | a new pairing leaves no plaintext key in `home/` |
| Approval screen with its two protections; built, and passes in a VM | – | the tests of section 4 also pass on the tablet |
| Key service core with TPM storage and PIN; built, off by default, tested in a VM | – | a user program cannot read the key or get a signature |
| The agent as its own user, using the key service instead of its own key file; separate admin key in the membership log; built, on by default on bare-metal MinOS | the above | no readable key in the user's home, and the key service is on by default |
| Unlock code, then security key, then fingerprint | the key service | each works alone; removing one keeps the others |
| Vault and recovery key replacement | key service on two devices | a locked tablet is opened with a key from another device |
| Publisher-approved sealing | offline publisher key | an image re-signed with `db.key` unlocks neither the disk nor the keys |
| AI key broker | vault | no API key in any harness's environment or files |
