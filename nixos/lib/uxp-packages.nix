{ pkgs, uxp }:
{
  uxp-agent = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-agent";
    version = "0.1.0";
    src = uxp;
    sourceRoot = "${uxp.name or "source"}/uxp-fabric-node";
    cargoLock = {
      lockFile = "${uxp}/uxp-fabric-node/Cargo.lock";
      allowBuiltinFetchGit = true;
    };
    nativeBuildInputs = with pkgs; [
      cmake
      pkg-config
      perl
    ];
    cargoBuildFlags = [
      "-p"
      "uxp-fabric-agent"
    ];
    cargoTestFlags = [
      "-p"
      "uxp-fabric-agent"
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
    preBuild = ''
      # Build bundled aws-lc-sys instead of requiring a system aws-lc package.
      unset AWS_LC_SYS_USE_SYSTEM
    '';
  };

  uxp-fsd = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-fsd";
    version = "0.1.0";
    src = uxp;
    sourceRoot = "${uxp.name or "source"}/uxp-desktop";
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
    ];
    postPatch = ''
      rm -rf target ../uxp-core/target
    '';
  };

  uxp-guest-gateway = pkgs.rustPlatform.buildRustPackage {
    pname = "uxp-guest-gateway";
    version = "0.1.0";
    src = uxp;
    sourceRoot = "${uxp.name or "source"}/uxp-guest-gateway";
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
