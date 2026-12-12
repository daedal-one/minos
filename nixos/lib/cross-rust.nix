# Native x86_64 -> aarch64-unknown-linux-gnu Rust cross-compilation toolchain
# built entirely from cache.nixos.org artifacts (zero LLVM/rustc rebuilds, zero QEMU).
#
# Combines:
# - native x86_64 `rustc.unwrapped` & `cargo` (fast host compiler)
# - `aarch64-linux` `rust-std` (`lib/rustlib/aarch64-unknown-linux-gnu`) from the exact same nixpkgs rev
# - cached `pkgsCross.aarch64-multiplatform.stdenv.cc` (`aarch64-unknown-linux-gnu-gcc`)
{
  pkgsBuild,
  pkgsHost,
}:
let
  lib = pkgsBuild.lib;
  targetTriple = "aarch64-unknown-linux-gnu";
  crossCc = pkgsBuild.pkgsCross.aarch64-multiplatform.stdenv.cc;

  # Native x86_64 rustc with aarch64-unknown-linux-gnu standard library merged in.
  crossRustc = pkgsBuild.runCommand "rustc-cross-${targetTriple}-${pkgsBuild.rustc.version}" { } ''
    mkdir -p $out/bin $out/lib/rustlib
    for b in ${pkgsBuild.rustc.unwrapped}/bin/*; do
      ln -s "$b" "$out/bin/$(basename "$b")"
    done
    for l in ${pkgsBuild.rustc.unwrapped}/lib/*; do
      base=$(basename "$l")
      if [ "$base" != "rustlib" ]; then
        ln -s "$l" "$out/lib/$base"
      fi
    done
    for r in ${pkgsBuild.rustc.unwrapped}/lib/rustlib/*; do
      ln -s "$r" "$out/lib/rustlib/$(basename "$r")"
    done
    ln -s "${pkgsHost.rustc.unwrapped}/lib/rustlib/${targetTriple}" \
      "$out/lib/rustlib/${targetTriple}"
  '';

  # Collect PKG_CONFIG_PATH from aarch64 target buildInputs (all cached on cache.nixos.org).
  mkTargetPkgConfigPath =
    targetBuildInputs:
    lib.concatStringsSep ":" (
      lib.concatMap (
        p:
        let
          dev = p.dev or p;
        in
        [
          "${dev}/lib/pkgconfig"
          "${dev}/share/pkgconfig"
        ]
      ) targetBuildInputs
    );

  crossEnv = {
    CARGO_BUILD_TARGET = targetTriple;
    RUSTC = "${crossRustc}/bin/rustc";
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER = "${crossCc}/bin/${targetTriple}-cc";
    CC_aarch64_unknown_linux_gnu = "${crossCc}/bin/${targetTriple}-cc";
    CXX_aarch64_unknown_linux_gnu = "${crossCc}/bin/${targetTriple}-c++";
    AR_aarch64_unknown_linux_gnu = "${crossCc}/bin/${targetTriple}-ar";
    PKG_CONFIG_ALLOW_CROSS = "1";
    # Fast aarch64 builds without fat LTO.
    CARGO_PROFILE_RELEASE_LTO = "false";
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "8";
  };
in
{
  inherit
    targetTriple
    crossCc
    crossRustc
    crossEnv
    mkTargetPkgConfigPath
    ;
  cargo = pkgsBuild.cargo;
}
