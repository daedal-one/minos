# The `minos` command, repositories and updates

**Status:** Implemented.
**Related:** [machine-customization.md](./machine-customization.md) · [system-architecture.md](./system-architecture.md)

## 1. One command

Everything a user does to the system from a terminal starts with `minos`. `minos` alone lists the commands, and `minos <command>` lists its actions.

| Command | Does | Runs |
| :--- | :--- | :--- |
| `minos status` | Version, updates and extensions of this computer | – |
| `minos update [install\|check\|clean]` | System updates; without an action, `install` | `minos-updater` |
| `minos ext <list\|info\|enable\|disable>` | System extensions | `minos-ext` |
| `minos repo <list\|add\|remove>` | Where extensions come from | `uxp-boot repo` |
| `minos kargs <list\|append\|remove\|clear>` | Kernel arguments | `minos-kargs` |
| `minos disk <escrow\|reseal>` | Recovery key and automatic unlocking | `minos-escrow-vault`, `minos-reseal-tpm2` |
| `minos agent …` | Assistant workspaces | `minosctl` |

- **Each module registers its own commands** in `minos.cli.commands`. Help and shell completion are generated from that, so they never show something the image does not have.
- **Administrator rights are asked for when needed.** An action marked `root` runs through `sudo`; the user does not have to know which ones those are.
- **The old names stay** as the programs behind it, for services and scripts. Documentation and messages use `minos`.
- **Not included:** `mise`, which is an upstream tool with its own documentation (help points to it), and internal programs such as `uxp-boot`, `minos-sandbox` and the first-boot screen.

## 2. Repositories and keys

One list says where things come from and who may sign them. The updater, `minos ext` and the initrd all read it.

```json
{
  "repositories": [
    {
      "name": "minos",
      "sources": ["fabric:", "https://…"],
      "provides": ["system", "extensions"],
      "keys": ["<ML-DSA-65 public key>"]
    }
  ]
}
```

- **The image carries MinOS's own list**, `/etc/minos-repositories.json`, generated from `minos.repositories`. The same file is in the initrd, so each generation boots with its own list. The image is signed, so a signed update is what changes addresses and keys.
- **The user's additions** are in `/etc/minos/repositories.json` on the state partition, written by `minos repo add <address>` and `minos repo remove <name>`. An added entry cannot replace one of the image, and a damaged file is ignored with a warning, so it never blocks updates or the boot.
- **`fabric:`** stands for the user's own devices, which are always asked first. Other sources are `https://` addresses or folders.
- **Keys count only for their own repository**, and only for what it `provides`. `minos repo add` shows the fingerprint of the key and asks. It never grants `system`, whatever the repository says of itself; that takes an explicit `--system`, for people who build their own MinOS.
- **Extensions come from the same list.** If two repositories offer a name, the user has to write `<repository>/<name>`. An enabled extension stays with its repository: the initrd checks it with the keys of that one, and no longer loads it when the repository is removed.

Set the address of MinOS's server with `minos.updates.sources`. The bare-metal image trusts every public key in `nixos/keys/` (`minos.updates.publisherPublicKeys`), and `publish-update.sh` refuses to sign with any other. To build MinOS with your own key, replace the file there.

### Publishing

A repository is a folder of static files, for any HTTPS server.

- `uxp-boot publish` adds a system release, `uxp-boot ext publish` an extension.
- `uxp-boot repo create --repo <folder> --name <name> --seed <file>` writes `repository.json`, which `minos repo add` reads.

### Changing the key

1. Add the new public key to `nixos/keys/` and release generation N, signed with the old key.
2. Sign N+1 with the new key.
3. Remove the old key from `nixos/keys/`, in N+1 or later.

A computer that was off during step 1 cannot verify N+1. The repository therefore also keeps the newest release signed with each key (`channels/<arch>/<channel>.<key>.json`): that computer finds N there, and N+1 after it has started N. Do not delete the files of N.

This handles a planned change. A stolen key could also sign a list; recovering from that needs a second, offline key, which is left for later.

An image without a key uses `publisher.pub`, stored when MinOS was installed, as before.

## 3. Updates in the desktop

- **Settings > System > Updates** (`cosmic-settings updates`) shows the running version, what is available or ready and when it last checked, with one button: "Check now", "Download" or "Restart". Below it are Secure Boot, disk unlocking and the recovery key.
- **One notification per version** (`minos-update-notice`), when it is ready to start, or when it is available if automatic downloads are off (`minos.updates.autoStage`). A click opens that page. It is not repeated.
- **The UXP applet shows nothing about MinOS itself.** It is about the user's devices and what they may do.
- All of them read `/run/minos/update-status.json`. The buttons start `minos-updater.service` and `minos-update-install.service`, which administrators may do without a password. The approval screen's diagnostics keep their update check, because they must work without a desktop.
