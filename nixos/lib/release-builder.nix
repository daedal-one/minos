# Pure-Nix builder for MinOS bare-metal Unified Kernel Images (UKIs), composefs EROFS
# metadata images, CAS blob trees, and self-contained Generation 1 release repositories.
{
  pkgs,
  lib,
  bareMetalConfig,
  uxpBoot,
  generation ? 1,
  publisherSeedFile ? null,
  # The blobs are a full copy of the closure; publishing rebuilds them, so callers that only
  # need the root CID (the update VM test) can leave them out of the store.
  keepBlobs ? true,
}:
let
  system = pkgs.stdenv.hostPlatform.system;
  toplevel = bareMetalConfig.system.build.toplevel;
  closure = pkgs.closureInfo { rootPaths = [ toplevel ]; };

  kernelFile = "${bareMetalConfig.boot.kernelPackages.kernel}/${bareMetalConfig.system.boot.loader.kernelFile}";
  initrdFile = "${bareMetalConfig.system.build.initialRamdisk}/${bareMetalConfig.system.boot.loader.initrdFile}";
  osReleaseFile = "${toplevel}/etc/os-release";

  efiArch =
    if pkgs.stdenv.hostPlatform.isx86_64 then
      "x64"
    else if pkgs.stdenv.hostPlatform.isAarch64 then
      "aa64"
    else
      throw "Unsupported UEFI architecture for MinOS UKI: ${system}";

  systemdStub = "${pkgs.systemd}/lib/systemd/boot/efi/linux${efiArch}.efi.stub";
  systemdBootEfi = "${pkgs.systemd}/lib/systemd/boot/efi/systemd-boot${efiArch}.efi";

  # 1. Build deterministic composefs EROFS metadata image + deduplicated BLAKE3 CAS blobs
  erofsBundle =
    pkgs.runCommand "minos-erofs-gen${toString generation}"
      {
        nativeBuildInputs = [ uxpBoot ];
      }
      ''
        BLOBS="${if keepBlobs then "$out/blobs" else "$TMPDIR/blobs"}"
        mkdir -p "$out" "$BLOBS"
        cp "${closure}/store-paths" "$out/store-paths"
        uxp-boot build-erofs \
          --store-root /nix/store \
          --paths-file "${closure}/store-paths" \
          --blobs "$BLOBS" \
          --out "$out/os.erofs" > "$out/root-cid"
        tr -d '\n' < "$out/root-cid" > "$out/root-cid.clean"
        mv "$out/root-cid.clean" "$out/root-cid"
      '';

  baseKernelParams = lib.concatStringsSep " " (
    [ "init=${toplevel}/init" ]
    ++ (lib.filter (
      p:
      !(lib.hasPrefix "minos.gen=" p)
      && !(lib.hasPrefix "minos.cid=" p)
      && !(lib.hasPrefix "minos.state=" p)
      && !(lib.hasPrefix "minos.offline_fallback" p)
    ) bareMetalConfig.boot.kernelParams)
  );

  rescueBaseKernelParams = lib.concatStringsSep " " (
    [ "init=${toplevel}/init" ]
    ++ (lib.filter (
      p:
      !(lib.hasPrefix "minos.gen=" p)
      && !(lib.hasPrefix "minos.cid=" p)
      && !(lib.hasPrefix "minos.state=" p)
      && !(lib.hasPrefix "minos.offline_fallback" p)
      && p != "quiet"
      && p != "splash"
    ) bareMetalConfig.boot.kernelParams)
  );

  # 2. Assemble Unified Kernel Image (`minos-gen<N>.efi`) pinning exact `minos.gen` & `minos.cid`
  uki =
    pkgs.runCommand "minos-uki-gen${toString generation}.efi"
      {
        nativeBuildInputs = [ pkgs.systemdUkify ];
      }
      ''
        ROOT_CID="$(cat ${erofsBundle}/root-cid)"
        CMDLINE="${baseKernelParams} minos.gen=${toString generation} minos.cid=$ROOT_CID minos.state=/mnt/state minos.offline_fallback=0"
        grep -Ev '^(PRETTY_NAME|SORT_KEY|VERSION_ID)=' "${osReleaseFile}" > "$TMPDIR/os-release-gen" || true
        cat >> "$TMPDIR/os-release-gen" <<'EOF'
PRETTY_NAME="MinOS (Generation ${toString generation})"
SORT_KEY=minos
VERSION_ID=${toString generation}
EOF
        ukify build \
          --linux="${kernelFile}" \
          --initrd="${initrdFile}" \
          --stub="${systemdStub}" \
          --os-release="@$TMPDIR/os-release-gen" \
          --cmdline="$CMDLINE" \
          --uname="${bareMetalConfig.boot.kernelPackages.kernel.modDirVersion}" \
          --output="$out"
      '';

  # 3. Assemble Rescue UKI (`minos-rescue.efi`) with distinct `.cmdline` (`minos.rescue=1 rd.systemd.unit=rescue.target`)
  # so its TPM2 PCR 11 measurement never matches normal boot auto-unlock policies (requires LUKS2 recovery passphrase).
  rescueUki =
    pkgs.runCommand "minos-rescue.efi"
      {
        nativeBuildInputs = [ pkgs.systemdUkify ];
      }
      ''
        ROOT_CID="$(cat ${erofsBundle}/root-cid)"
        CMDLINE="${rescueBaseKernelParams} minos.gen=${toString generation} minos.cid=$ROOT_CID minos.state=/mnt/state minos.offline_fallback=0 minos.rescue=1 plymouth.enable=0 rd.systemd.unit=rescue.target rd.luks.options=tpm2-device=none"
        cat > "$TMPDIR/os-release-rescue" <<'EOF'
ID=minos-rescue
NAME="MinOS Rescue"
PRETTY_NAME="MinOS Rescue Recovery (LUKS2 Recovery Key)"
SORT_KEY=zz-minos-rescue
VERSION_ID=0
EOF
        ukify build \
          --linux="${kernelFile}" \
          --initrd="${initrdFile}" \
          --stub="${systemdStub}" \
          --os-release="@$TMPDIR/os-release-rescue" \
          --cmdline="$CMDLINE" \
          --uname="${bareMetalConfig.boot.kernelPackages.kernel.modDirVersion}" \
          --output="$out"
      '';

  # 4. Build a ready-to-seed Generation 1 static repository.
  # WARNING: When `publisherSeedFile == null`, this signs with an ephemeral/anonymous keypair;
  # anonymous bootstrap repos MUST be re-signed via `publish-update.sh` with the user's offline
  # OS Release Publisher key (`publisher.seed`) before production deployment.
  bootstrapRepo =
    pkgs.runCommand "minos-bootstrap-repo-gen${toString generation}"
      {
        nativeBuildInputs = [ uxpBoot ];
      }
      ''
        mkdir -p "$TMPDIR/keys" "$out"
        ${
          if publisherSeedFile != null then
            ''SEED_FILE="${publisherSeedFile}"''
          else
            ''
              # Ephemeral anonymous bootstrap keygen (re-signed via `publish-update.sh` with offline publisher key)
              uxp-boot keygen --out "$TMPDIR/keys" >/dev/null
              SEED_FILE="$TMPDIR/keys/publisher.seed"
            ''
        }
        uxp-boot publish \
          --repo "$out" \
          --store-root /nix/store \
          --paths-file "${closure}/store-paths" \
          --uki "${uki}" \
          --rescue-uki "${rescueUki}" \
          --gen "${toString generation}" \
          --channel stable \
          --arch "${system}" \
          --seed "$SEED_FILE"
        cp "${systemdBootEfi}" "$out/ukis/systemd-boot${efiArch}.efi"
      '';
in
{
  inherit
    toplevel
    closure
    erofsBundle
    uki
    rescueUki
    bootstrapRepo
    systemdBootEfi
    efiArch
    ;
}
