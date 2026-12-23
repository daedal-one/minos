# MinOS Key Protection, Vault and Recovery

**Status:** design, 2026-12-23. The approval screen and the core of the key service are built;
[section 11](#11-order-of-work) says how far. **Nothing else here is implemented yet** unless it
says so. It applies the UXP chapters *Key Protection* and *The Vault*
(`uxp-spec/spec/16-key-protection.md` and `17-vault.md` in the UXP repository) to MinOS.
Where the two differ, the UXP chapters win.

## 1. Where MinOS stands today

| Item | Today | Target |
|---|---|---|
| UXP device key | readable file in the user's home | key service, sealed by the TPM and the user's login |
| `uxp-agent` | a user service, with the user's own identity | its own system user, one per MinOS user |
| Disk recovery key | plaintext in `hardware-vault.json`, copied in plaintext to `home/.vault` | a `recovery` item in the vault; no readable copy on the device |
| TPM sealing | PCR 7 only: any image signed by this machine's own key unlocks the disk | also needs a system image approved by the publisher |
| OS release signature | ML-DSA-65, key in a file on the publishing Mac | ML-DSA-65 and SLH-DSA, key offline |
| AI provider API keys | plaintext in `~/.config/minos/agent.json` (launcher) and `agent-credentials/<harness>.env` (harnesses, read only in `crates/minos-harness/src/credentials.rs`) | a `service` item, used through a broker |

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

## 4. Approving on MinOS

The methods and slots are those of the UXP chapter. No fingerprint reader, security key or
second device is needed.

| The device has | What the user does |
|---|---|
| nothing special | types a PIN of six or more digits |
| a fingerprint reader | touches it; the PIN is needed after each restart and once a day |
| a security key | plugs it in or holds it near, enters its PIN and touches it |

**Why not a window on the desktop.** Any program started without a Wayland security context may
draw over other windows, capture the screen and send key presses. The test below does all three
on a normal COSMIC desktop. The app sandbox closes this for confined apps, but
not for the terminal, the file manager, the editor, or anything started from them.

**The approval screen.** MinOS uses a separate full-screen session on its own virtual terminal,
as the login screen does:

- `uxp-approve-screen.service` runs as the system user `uxp-approve`, with a minimal compositor
  that shows one program. It is built without X11, because any program could otherwise make it
  start an X server. The screen draws its own on-screen keyboard, for
  tablets.
- The user's programs are clients of a different compositor on a different terminal. They
  cannot draw there, capture it, or send it input. This relies on the user having **no access
  to raw input devices**: accounts MUST NOT be in the `input` group or have write access to
  `/dev/uinput`. MinOS accounts are not in that group today. Packages that add such access,
  as some game controller tools do, MUST be left out or made to ask.
- A program's request shows a notification: *Something is waiting for your approval*. The user
  presses **Ctrl+Alt+Shift+Esc**, and `uxp-approve` shows the request. systemd's `logind` handles
  this combination (since version 257) and announces it as `SecureAttentionKey`.
- The screen shows the user's chosen phrase, readable only by `uxp-approve`, so an imitation in the
  desktop can be recognised. The user chooses it on the screen itself, the first time it opens, so
  no desktop program sees it. A notification at login asks for it until then. Once set, only root
  can clear it, with `uxp-approve forget-phrase --uid N`: COSMIC does not report that it is locked,
  so whoever finds the device could otherwise replace it.
- After the answer, the system returns to the desktop.

**How the key service uses it.** The code is `crates/uxp-approve` and
`nixos/modules/approval-screen.nix`, enabled wherever COSMIC is.

- `uxp-approve-broker.service` keeps the requests. The key service connects to
  `/run/uxp-approve/request.sock`, which only root and the group `uxp-key` can reach, and says what
  to show and what to ask for. It gets back what the user typed, and says whether it was right.
- The broker never stores a PIN, not even a hash, which would be quickly guessed. Checking it is
  the key service's work.
- The user's programs can only learn how many requests wait for that user, and whether there is a
  phrase. After three refused or expired requests in an hour, notifications stop until the user
  opens the screen.
- `uxp-keyd set-pin` and `uxp-keyd change-pin` open the way to a PIN. They only ask; the PIN is
  typed on the approval screen.

**Two protections it needs.** Without them, a program of the user can take the screen away:

1. **Lock the terminal.** `logind` lets any program in the user's login session switch terminals,
   with `loginctl activate` for example. Before showing anything, a root helper switches to the
   approval terminal and locks switching in the kernel (`VT_LOCKSWITCH`). It then checks that it
   arrived, and tries again if not. It unlocks when the screen closes, also after a crash. If it
   cannot get there, no approval screen opens and nothing can be approved.
2. **Only root opens the display device.** The kernel gives control of the display to whoever opens
   `/dev/dri/card*` while nobody has it, which is the case for an instant at each switch. A udev
   rule makes these files `root`, `0600`, without the `uaccess` tag. Compositors get the device from
   `logind`, and programs draw through `/dev/dri/renderD*`, which stays open to them. Any MinOS
   program that opens `card*` itself would stop working.

**Tested** on 2026-12-23 with the real screen, in an x86_64 virtual machine with nixpkgs' COSMIC:
the flake check `approval-screen`. `approval-screen.unprotected` leaves the protections out, and
has to fail.

| A program of the user tries to | Without the two protections | With them |
|---|---|---|
| cover, capture or type into the screen, or read what is typed there | fails | fails |
| read its memory, stop it, or fake the key combination | fails | fails |
| switch away while it is open | **works** from the login session | fails |
| keep it from opening by asking to switch all the time | **works**, 5 of 5 | fails, 5 of 5 |
| take control of the display during the switch | **works**, first try | fails, 10 of 10 |

- The last attack also had copies of COSMIC's own display handles, as if the compositor itself were
  malicious.
- Twenty switches there and back worked. The screen also opens from a locked desktop, which stays
  locked, and from the login screen.
- Choosing the phrase, a wrong and then a right PIN, refusing, and the number pad with a pointer
  all work. The user's programs can neither read the phrase, nor send a request, nor act as the
  screen.
- A bare `cosmic-comp`, started as at first boot, still works with the device rule.

**Not tested yet:**

1. real hardware, suspend, several screens and the NVIDIA driver;
2. AgentShell's session, and confined apps drawing on a real graphics card, under the device rule;
3. which button on tablets can take the place of the key combination. A long press of the power
   button is the first candidate;
4. a real touch screen, the on-screen keyboard for text, and the phrase after a restart on an
   installed system.

If it proves unreliable on some hardware, approvals there go to a second device, or to a security
key with its own display.

**Setting up** (planned). First boot asks for a PIN right after the account is created, offers the
fingerprint reader and a security key if it finds them, and recommends a second method. The
user can skip this. The device then works as an ordinary member that cannot approve, and
says so.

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
