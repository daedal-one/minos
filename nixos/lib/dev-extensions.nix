# Developer system extensions: tools that mise cannot install, or that need device rules.
# Each one is published and enabled on its own (docs/machine-customization.md, section 4.6).
{ pkgs }:
let
  inherit (pkgs) lib;
  build = args: import ./extension-builder.nix ({ inherit pkgs lib; } // args);

  # Libraries that native Rust, Node, Python and C projects look for most often.
  devLibs = pkgs.buildEnv {
    name = "minos-dev-libraries";
    paths = lib.concatMap (p: [ (lib.getDev p) (lib.getLib p) ]) (
      with pkgs; [ bzip2 curl libffi libxml2 ncurses openssl readline sqlite xz zlib zstd ]
    );
    pathsToLink = [ "/include" "/lib" "/share/pkgconfig" ];
    ignoreCollisions = true;
  };

  # There is no /usr/include: the compiler and pkg-config are told where the libraries are.
  # `-idirafter` keeps a project's own copy of a library first.
  gcc = pkgs.gcc.override (old: {
    extraBuildCommands = (old.extraBuildCommands or "") + ''
      echo "-idirafter ${devLibs}/include" >> $out/nix-support/cc-cflags
      echo "-L${devLibs}/lib" >> $out/nix-support/cc-ldflags
    '';
  });
  pkgConfig = pkgs.writeShellScriptBin "pkg-config" ''
    export PKG_CONFIG_PATH="''${PKG_CONFIG_PATH:+$PKG_CONFIG_PATH:}${devLibs}/lib/pkgconfig:${devLibs}/share/pkgconfig"
    exec ${lib.getExe pkgs.pkg-config-unwrapped} "$@"
  '';

  # aclocal looks for macros only in its own package; add those of libtool and pkg-config.
  aclocal = lib.hiPrio (
    pkgs.writeShellScriptBin "aclocal" ''
      export ACLOCAL_PATH="''${ACLOCAL_PATH:+$ACLOCAL_PATH:}${pkgs.libtool}/share/aclocal:${pkgs.pkg-config-unwrapped}/share/aclocal"
      exec ${pkgs.automake}/bin/aclocal "$@"
    ''
  );

  # `uaccess` gives a device to whoever sits at the machine. The file must sort before
  # 73-seat-late.rules, which applies the tag. systemd already covers Android phones.
  hardwareRules = pkgs.writeTextDir "70-minos-dev-hardware.rules" ''
    ACTION=="remove", GOTO="minos_dev_hardware_end"
    # Serial adapters and boards with a USB serial port
    SUBSYSTEM=="tty", KERNEL=="ttyUSB[0-9]*|ttyACM[0-9]*", TAG+="uaccess"
    SUBSYSTEM!="usb|hidraw", GOTO="minos_dev_hardware_end"
    # CMSIS-DAP probes
    ATTRS{product}=="*CMSIS-DAP*", TAG+="uaccess"
    # ST-Link, STM32 bootloader
    ATTRS{idVendor}=="0483", ATTRS{idProduct}=="3744|3748|374[a-f]|375[0-7]|df11", TAG+="uaccess"
    # Espressif, Raspberry Pi (Pico, Debug Probe), SEGGER J-Link
    ATTRS{idVendor}=="303a|2e8a|1366", TAG+="uaccess"
    # USBasp, USBtinyISP
    ATTRS{idVendor}=="16c0", ATTRS{idProduct}=="05dc", TAG+="uaccess"
    ATTRS{idVendor}=="1781", ATTRS{idProduct}=="0c9f", TAG+="uaccess"
    LABEL="minos_dev_hardware_end"
  '';
in
{
  dev-core = build {
    name = "dev-core";
    summary = "C and C++ compilers, build tools, debuggers and network tools";
    manPackages = [ pkgs.pkg-config-unwrapped ];
    packages = with pkgs; [
      # Building
      gcc # the one defined above, not pkgs.gcc
      binutils
      gnumake
      pkgConfig
      autoconf
      automake
      aclocal
      libtool
      m4
      patchelf
      # Debugging and profiling
      gdb
      valgrind
      perf
      ltrace
      rr
      # Network
      tcpdump
      wireshark-cli
      nmap
      mtr
      iperf3
      socat
    ];
  };

  # On its own because of its size: bpftrace brings LLVM and Clang.
  dev-tracing = build {
    name = "dev-tracing";
    summary = "Tracing of the kernel and of running programs with bpftrace";
    packages = [ pkgs.bpftrace ];
  };

  dev-containers = build {
    name = "dev-containers";
    summary = "Rootless containers with Podman and Distrobox, and QEMU/KVM virtual machines";
    requires = [ "containers" ];
    packages = with pkgs; [
      podman
      buildah
      skopeo
      distrobox
      qemu_kvm
      virtiofsd
    ];
  };

  dev-hardware = build {
    name = "dev-hardware";
    summary = "Tools and device access for Android phones, microcontrollers and debug probes";
    packages = with pkgs; [
      android-tools # adb, fastboot
      openocd
      probe-rs-tools
      esptool
      avrdude
      dfu-util
      flashrom
      picocom
    ];
    exports.udev_rules = [ "${hardwareRules}/70-minos-dev-hardware.rules" ];
  };
}
