# Firefox with enterprise policies, sandboxed. See docs/system-architecture.md, "Browser policies"
# and "App sandbox".
{ config, lib, pkgs, ... }:
let
  cfg = config.minos.browser;
  sandbox = import ../lib/sandbox.nix;
  sandboxApp = import ../lib/sandbox-app { inherit pkgs; };

  # The NixOS module calls `.override` on the package, so the sandbox has to be overridable too.
  firefox = lib.makeOverridable (
    args:
    sandboxApp {
      package = pkgs.firefox.override args;
      appId = "org.mozilla.firefox";
      gui = [ "firefox" ];
      network = true;
      audio = true;
      hidraw = true;
      homeDirs = [ "Downloads" ];
      readOnlyPaths = [ "/run/minos-firefox" ];
      etc = [ "firefox" ];
      passEnv = [
        "MOZ_ENABLE_WAYLAND"
        "MOZ_LOG"
        "MOZ_SANDBOX_LOGGING"
        "NIXOS_OZONE_WL"
      ];
      # Firefox finds its running instance, and media keys find Firefox, by these names.
      dbus = [ "--own=org.mpris.MediaPlayer2.firefox.*" ];
    }
  ) { };

  # Each leaf is a default, so `minos.browser.policies` can override any of them.
  defaultPolicies = lib.mapAttrsRecursive (_: lib.mkDefault) {
    DisableTelemetry = true;
    DisableFirefoxStudies = true;
    DontCheckDefaultBrowser = true;
    OverrideFirstRunPage = "";
    OverridePostUpdatePage = "";
    FirefoxHome = {
      SponsoredTopSites = false;
      SponsoredPocket = false;
    };
    FirefoxSuggest.SponsoredSuggestions = false;
    UserMessaging = {
      ExtensionRecommendations = false;
      FeatureRecommendations = false;
      MoreFromMozilla = false;
      SkipOnboarding = true;
    };
    EnableTrackingProtection = {
      Value = true;
      Cryptomining = true;
      Fingerprinting = true;
    };
    Preferences = {
      # COSMIC's file chooser through the portal.
      "widget.use-xdg-desktop-portal.file-picker" = {
        Value = 1;
        Status = "default";
      };
      # VA-API decoding; Firefox's driver blocklist still applies (nothing is force-enabled).
      "media.ffmpeg.vaapi.enabled" = {
        Value = true;
        Status = "default";
      };
      # Cameras through the portal: the sandbox has no /dev/video*.
      "media.webrtc.camera.allow-pipewire" = {
        Value = true;
        Status = "default";
      };
    };
  };

  basePolicies = (pkgs.formats.json { }).generate "firefox-policies.json" {
    inherit (config.programs.firefox) policies;
  };
in
{
  options.minos.browser = {
    enable = lib.mkEnableOption "Firefox as the system browser";
    policies = lib.mkOption {
      type = (pkgs.formats.json { }).type;
      default = { };
      description = ''
        Firefox enterprise policies (https://mozilla.github.io/policy-templates/) added to, or
        overriding, the MinOS defaults. Fixed at image build time.
      '';
    };
    policyDropInDir = lib.mkOption {
      type = lib.types.str;
      default =
        if config.minos.bareMetal.enable then
          "/mnt/state/persist/current/etc/minos/firefox-policies.d"
        else
          "/etc/minos/firefox-policies.d";
      defaultText = lib.literalMD "`/etc/minos/firefox-policies.d`, on the state partition on bare metal";
      description = ''
        Root-owned directory of `*.json` policy files (`{"policies": {…}}`) an administrator can
        add on a running system. Merged in name order over the built-in policies at boot, or on
        `systemctl restart minos-firefox-policies`.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    programs.firefox = {
      enable = true;
      package = firefox;
      policies = lib.mkMerge [ defaultPolicies cfg.policies ];
    };

    xdg.mime = {
      enable = true;
      defaultApplications = lib.genAttrs [
        "text/html"
        "application/xhtml+xml"
        "x-scheme-handler/http"
        "x-scheme-handler/https"
      ] (_: "firefox.desktop");
    };

    # Firefox reads /etc/firefox/policies/policies.json *instead of* the file in its package, and
    # only that one file, so administrator additions have to be merged into it.
    environment.etc."firefox/policies/policies.json".source =
      lib.mkForce "/run/minos-firefox/policies.json";

    systemd.services.minos-firefox-policies = {
      description = "Merge Firefox enterprise policies";
      wantedBy = [ "multi-user.target" ];
      before = [ "greetd.service" "display-manager.service" ];
      unitConfig.RequiresMountsFor = cfg.policyDropInDir;
      path = [ pkgs.jq ];
      serviceConfig = sandbox.strict // {
        Type = "oneshot";
        RemainAfterExit = true;
        RuntimeDirectory = "minos-firefox";
        RuntimeDirectoryPreserve = true;
      };
      script = ''
        install -d -m 0755 /run/minos-firefox
        tmp=/run/minos-firefox/policies.json.tmp
        install -m 0644 ${basePolicies} "$tmp"
        shopt -s nullglob
        for f in ${lib.escapeShellArg cfg.policyDropInDir}/*.json; do
          if jq -e '.policies | type == "object"' "$f" >/dev/null; then
            merged="$(jq -s '.[0] * .[1]' "$tmp" "$f")"
            printf '%s\n' "$merged" > "$tmp"
          else
            echo "skipping $f: not a JSON object with a \"policies\" object" >&2
          fi
        done
        mv "$tmp" /run/minos-firefox/policies.json
      '';
    };
  };
}
