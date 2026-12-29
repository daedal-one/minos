{ pkgs, uxp }:
let
  cleanUxpSrc = pkgs.lib.cleanSourceWith {
    src = uxp;
    filter = name: _type:
      let
        base = baseNameOf (toString name);
      in
      !(base == "target"
        || base == ".build"
        || base == "build"
        || base == ".git"
        || pkgs.lib.hasSuffix ".pdf" base
        || base == "uxp_spec.txt");
  };
in
{
  uxp-agent = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-agent";
    version = "0.1.0";
    src = cleanUxpSrc;
    sourceRoot = "${cleanUxpSrc.name or "source"}/uxp-fabric-node";
    cargoLock = {
      lockFile = "${uxp}/uxp-fabric-node/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = with pkgs; [
      cmake
      pkg-config
      perl
      rustPlatform.bindgenHook
    ];
    buildInputs = with pkgs; [
      alsa-lib
      pipewire
    ];
    cargoBuildFlags = [
      "-p"
      "uxp-fabric-agent"
      "--features"
      "pipewire"
    ];
    cargoTestFlags = [
      "-p"
      "uxp-fabric-agent"
      "--features"
      "pipewire"
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
    preBuild = ''
      # Build bundled aws-lc-sys instead of requiring a system aws-lc package.
      unset AWS_LC_SYS_USE_SYSTEM
    '';
  };

  uxp-keyd = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-keyd";
    version = "0.1.0";
    src = cleanUxpSrc;
    sourceRoot = "${cleanUxpSrc.name or "source"}/uxp-fabric-node";
    cargoLock = {
      lockFile = "${uxp}/uxp-fabric-node/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = with pkgs; [
      cmake
      pkg-config
      perl
    ];
    buildInputs = [ pkgs.tpm2-tss ];
    cargoBuildFlags = [
      "-p"
      "uxp-keyd"
      "--features"
      "tpm"
    ];
    cargoTestFlags = [
      "-p"
      "uxp-keyd"
      "--features"
      "tpm"
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
    preBuild = ''
      unset AWS_LC_SYS_USE_SYSTEM
    '';
  };

  uxp-fsd = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-fsd";
    version = "0.1.0";
    src = cleanUxpSrc;
    sourceRoot = "${cleanUxpSrc.name or "source"}/uxp-desktop";
    cargoLock = {
      lockFile = "${uxp}/uxp-desktop/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [ pkgs.fuse3 ];
    cargoBuildFlags = [
      "-p"
      "uxp-desktop-fsd"
      "--features"
      "fuse"
    ];
    cargoTestFlags = [
      "-p"
      "uxp-desktop-fsd"
      "--features"
      "fuse"
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
  };

  uxp-rds = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-rds";
    version = "0.1.0";
    src = cleanUxpSrc;
    sourceRoot = "${cleanUxpSrc.name or "source"}/uxp-desktop";
    cargoLock = {
      lockFile = "${uxp}/uxp-desktop/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = with pkgs; [
      cmake
      pkg-config
      perl
    ];
    cargoBuildFlags = [
      "-p"
      "uxp-desktop-rds"
    ];
    cargoTestFlags = [
      "-p"
      "uxp-desktop-rds"
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
    preBuild = ''
      unset AWS_LC_SYS_USE_SYSTEM
    '';
  };

  uxp-guest-gateway = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-guest-gateway";
    version = "0.1.0";
    src = cleanUxpSrc;
    sourceRoot = "${cleanUxpSrc.name or "source"}/uxp-guest-gateway";
    cargoLock = {
      lockFile = "${uxp}/uxp-guest-gateway/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = with pkgs; [
      cmake
      pkg-config
      perl
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
    preBuild = ''
      unset AWS_LC_SYS_USE_SYSTEM
    '';
  };
}
