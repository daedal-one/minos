# Daedal / MinOS USB Bootloader Theme & Splash Generator
#
# Builds deterministic GRUB2 (UEFI) theme + splash assets and legacy BIOS splash
# from the canonical MinOS logo (`minos/docs/minos-logo.svg`) using the Daedal
# dark palette (`#0B0E14` void, `#38BDF8` sky cyan, `#5E71EC` indigo, `#F3F5F8` text).
{ pkgs, logoSvg }:
let
  dejavuSans = "${pkgs.dejavu_fonts}/share/fonts/truetype/DejaVuSans.ttf";
  dejavuSansBold = "${pkgs.dejavu_fonts}/share/fonts/truetype/DejaVuSans-Bold.ttf";

  assets = pkgs.runCommand "minos-daedal-boot-theme" {
    nativeBuildInputs = [
      pkgs.librsvg
      pkgs.imagemagick
      pkgs.grub2
    ];
  } ''
    set -euo pipefail
    mkdir -p "$out/grub-theme"

    # 1. Render MinOS vector logo cleanly at crisp sizes
    rsvg-convert -w 180 -h 180 "${logoSvg}" -o logo-180.png
    rsvg-convert -w 96 -h 96 "${logoSvg}" -o logo-96.png

    # 2. Build 1920x1080 UEFI GRUB2 background (Daedal Void + subtle cyan/indigo halo + MinOS mark)
    magick -size 1920x1080 xc:"#0B0E14" \
      \( -size 1920x1080 radial-gradient:"rgba(56,189,248,0.14)-rgba(11,14,20,0)" -geometry +0-260 \) -compose screen -composite \
      \( -size 1920x1080 radial-gradient:"rgba(94,113,236,0.12)-rgba(11,14,20,0)" -geometry +260+240 \) -compose screen -composite \
      logo-180.png -gravity north -geometry +0+115 -compose over -composite \
      -fill "#F8FAFC" -font "${dejavuSansBold}" -pointsize 44 -gravity north -annotate +0+315 "MinOS" \
      -fill "#9BA7B8" -font "${dejavuSans}" -pointsize 18 -gravity north -annotate +0+374 "DAEDAL  ·  ZERO-SETUP APPLIANCE INSTALLER" \
      -fill "#1E293B" -draw "rectangle 480,425 1440,426" \
      -fill "#38BDF8" -draw "rectangle 880,424 1040,427" \
      -depth 8 PNG24:"$out/efi-splash.png"

    cp "$out/efi-splash.png" "$out/grub-theme/background.png"

    # 3. Build 640x480 legacy BIOS/ISOLINUX splash
    magick -size 640x480 xc:"#0B0E14" \
      \( -size 640x480 radial-gradient:"rgba(56,189,248,0.16)-rgba(11,14,20,0)" -geometry +0-120 \) -compose screen -composite \
      logo-96.png -gravity north -geometry +0+36 -compose over -composite \
      -fill "#F8FAFC" -font "${dejavuSansBold}" -pointsize 24 -gravity north -annotate +0+142 "MinOS" \
      -fill "#9BA7B8" -font "${dejavuSans}" -pointsize 11 -gravity north -annotate +0+174 "DAEDAL  ·  APPLIANCE INSTALLER" \
      -depth 8 PNG24:"$out/bios-splash.png"

    # 4. Generate GRUB2 bitmap fonts (.pf2) — iso-image.nix auto-loads all *.pf2 in grub-theme/
    grub-mkfont -s 20 -n "Daedal Sans 20" -o "$out/grub-theme/daedal-sans-20.pf2" "${dejavuSans}"
    grub-mkfont -s 22 -n "Daedal Sans Bold 22" -o "$out/grub-theme/daedal-sans-bold-22.pf2" "${dejavuSansBold}"
    grub-mkfont -s 14 -n "Daedal Sans 14" -o "$out/grub-theme/daedal-sans-14.pf2" "${dejavuSans}"

    # 5. Generate sleek selection bar sprites (solid cyan left accent + subtle cyan fill)
    magick -size 4x40 xc:"#38BDF8" PNG32:"$out/grub-theme/select_w.png"
    magick -size 16x40 xc:"rgba(56,189,248,0.14)" PNG32:"$out/grub-theme/select_c.png"
    magick -size 4x40 xc:"rgba(56,189,248,0.14)" PNG32:"$out/grub-theme/select_e.png"

    # 6. Write GRUB2 theme.txt (Daedal palette)
    cat > "$out/grub-theme/theme.txt" <<'EOF'
# MinOS · Daedal GRUB2 Theme
title-text: ""
desktop-image: "background.png"
desktop-color: "#0B0E14"
terminal-font: "Daedal Sans 14"
terminal-left: "12%"
terminal-top: "14%"
terminal-width: "76%"
terminal-height: "72%"
terminal-border: "0"

+ boot_menu {
  left = 22%
  top = 44%
  width = 56%
  height = 38%
  item_font = "Daedal Sans 20"
  selected_item_font = "Daedal Sans Bold 22"
  item_color = "#CBD5E1"
  selected_item_color = "#38BDF8"
  selected_item_pixmap_style = "select_*.png"
  item_height = 42
  item_padding = 12
  item_spacing = 8
  icon_width = 0
  icon_height = 0
  scrollbar = false
}

+ progress_bar {
  id = "__timeout__"
  left = 30%
  top = 86%
  width = 40%
  height = 24
  font = "Daedal Sans 14"
  text_color = "#9BA7B8"
  fg_color = "#38BDF8"
  bg_color = "#151B26"
  border_color = "#1E293B"
  text = "@TIMEOUT_NOTIFICATION_SHORT@"
}

+ label {
  left = 0%
  top = 92%
  width = 100%
  align = "center"
  font = "Daedal Sans 14"
  color = "#64748B"
  text = "Up/Down Select   ·   Enter Boot   ·   e Edit (add minos.manual=1 for shell)"
}
EOF
  '';
in
{
  grubTheme = "${assets}/grub-theme";
  efiSplashImage = "${assets}/efi-splash.png";
  biosSplashImage = "${assets}/bios-splash.png";
}
