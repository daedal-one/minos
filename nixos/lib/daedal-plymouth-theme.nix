# Daedal / MinOS Animated Plymouth Boot Splash Theme
#
# Generates a deterministic Plymouth `two-step` theme featuring:
# - UEFI firmware framebuffer / ACPI BGRT reuse (`UseFirmwareBackground=true`) when available
# - Animated concentric Daedal signal rings (matching https://daedal.one/ hero rings:
#   4 alternating-direction broken rings with subtle chromatic aberration)
# - MinOS watermark logo rendered from `minos/docs/minos-logo.svg`
# - Standard Plymouth LUKS2 passphrase prompt assets (copied from Plymouth's `spinner` theme)
{ pkgs, logoSvg }:
let
  themeName = "daedal";

  # Render the canonical MinOS mark for /etc/plymouth/logo.png and theme watermark.
  logoPng = pkgs.runCommand "minos-plymouth-logo.png" {
    nativeBuildInputs = [ pkgs.librsvg ];
  } ''
    rsvg-convert -w 48 -h 48 "${logoSvg}" -o "$out"
  '';

  watermarkPng = pkgs.runCommand "minos-plymouth-watermark.png" {
    nativeBuildInputs = [
      pkgs.librsvg
      pkgs.imagemagick
    ];
  } ''
    set -euo pipefail
    rsvg-convert -w 44 -h 44 "${logoSvg}" -o mark.png
    magick -size 180x56 xc:none \
      mark.png -gravity west -geometry +12+0 -compose over -composite \
      -fill "#E2E8F0" -font "${pkgs.dejavu_fonts}/share/fonts/truetype/DejaVuSans.ttf" \
      -pointsize 24 -gravity west -annotate +68+1 "MinOS" \
      -depth 8 PNG32:"$out"
  '';

  # Python script (build-time only) that emits 180 seamless SVG frames of the
  # Daedal concentric signal rings (6.0s C-infinity periodic loop at Plymouth's 30 FPS:
  # rounded caps, no chromatic aberration, organic out-of-phase harmonic easing).
  genFramesPy = pkgs.writeText "gen-daedal-throbber.py" ''
    import math
    import os
    import sys

    out_dir = sys.argv[1]
    frames = int(sys.argv[2])

    # Enterprise-refined Daedal rings: rounded strokes, balanced per-ring gaps,
    # and smooth multi-harmonic angular velocity (never reverses, C-inf periodic).
    # Tuple: (radius, color, gap_deg, half_turns, phase_offset_deg, harmonics)
    #   harmonics = list of (amplitude_deg, freq_cycles, phase_rad)
    offset = 90.0
    rings = [
        (96.0, "#b3b3b3", 44.0,  1,   0.0, [(14.0, 1, 0.3)]),
        (74.0, "#f9f9f9", 46.0, -2,  24.0, [(22.0, 2, 1.4)]),
        (54.0, "#b3b3b3", 50.0,  1, -18.0, [(20.0, 1, 2.7)]),
        (36.0, "#f9f9f9", 56.0, -2,  42.0, [(26.0, 1, 4.1), (8.0, 2, 0.8)]),
    ]

    def arc_path(r: float, start_deg: float, end_deg: float) -> str:
        s = math.radians(start_deg)
        e = math.radians(end_deg)
        x1, y1 = math.cos(s) * r, math.sin(s) * r
        x2, y2 = math.cos(e) * r, math.sin(e) * r
        large = 1 if abs(end_deg - start_deg) > 180.0 else 0
        sweep = 1 if end_deg > start_deg else 0
        return f"M {x1:.5f} {y1:.5f} A {r:g} {r:g} 0 {large} {sweep} {x2:.5f} {y2:.5f}"

    ring_specs = []
    for r, color, gap, half_turns, start_deg, harmonics in rings:
        half_gap = gap / 2.0
        arcs = [
            arc_path(r, offset + half_gap, offset + 180.0 - half_gap),
            arc_path(r, offset + 180.0 + half_gap, offset + 360.0 - half_gap),
        ]
        ring_specs.append((color, half_turns, start_deg, harmonics, arcs))

    for i in range(frames):
        u = i / frames
        groups = []
        for color, half_turns, start_deg, harmonics, arcs in ring_specs:
            deg = start_deg + half_turns * 180.0 * u
            for amp, freq, phase in harmonics:
                deg += amp * math.sin(2.0 * math.pi * freq * u + phase)
            paths_xml = "".join(
                f'<path d="{d}" stroke="{color}" fill="none" stroke-width="9.5" stroke-linecap="round"/>'
                for d in arcs
            )
            groups.append(f'<g transform="rotate({deg:.4f})">{paths_xml}</g>')

        svg = (
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="-130 -130 260 260" width="512" height="512" shape-rendering="geometricPrecision">\n'
            + "\n".join(f"  {g}" for g in groups)
            + "\n</svg>\n"
        )
        with open(os.path.join(out_dir, f"throbber-{i + 1:04d}.svg"), "w", encoding="utf-8") as f:
            f.write(svg)
  '';

  themePackage = pkgs.runCommand "minos-daedal-plymouth-theme" {
    nativeBuildInputs = [
      pkgs.python3
      pkgs.librsvg
      pkgs.imagemagick
      pkgs.findutils
    ];
  } ''
    set -euo pipefail
    themeDir="$out/share/plymouth/themes/${themeName}"
    mkdir -p "$themeDir" "$TMPDIR/svg" "$TMPDIR/hi"

    # Reuse Plymouth's standard dialog/LUKS prompt icons (lock, entry, bullet, capslock, keymap)
    for f in "${pkgs.plymouth}/share/plymouth/themes/spinner"/*.png; do
      base="$(basename "$f")"
      case "$base" in
        throbber-*.png|animation-*.png|watermark.png) continue ;;
        *) cp "$f" "$themeDir/$base" ;;
      esac
    done

    # Generate and rasterize 180 seamless Daedal rings throbber frames:
    # 4x supersampled (512x512) -> Lanczos downsampled to 128x128 RGBA PNG for crisp anti-aliasing.
    python3 "${genFramesPy}" "$TMPDIR/svg" 180
    find "$TMPDIR/svg" -name 'throbber-*.svg' -print0 | xargs -0 -P "''${NIX_BUILD_CORES:-4}" -I{} sh -c '
      base="$(basename "$1" .svg)"
      rsvg-convert -w 512 -h 512 "$1" -o "$2/$base.png"
      magick "$2/$base.png" -filter Lanczos -resize 128x128 -depth 8 PNG32:"$3/$base.png"
    ' _ {} "$TMPDIR/hi" "$themeDir"

    cp "${watermarkPng}" "$themeDir/watermark.png"

    cat > "$themeDir/${themeName}.plymouth" <<EOF
[Plymouth Theme]
Name=Daedal
Description=MinOS / Daedal animated rings boot splash reusing the UEFI BGRT framebuffer
ModuleName=two-step

[two-step]
Font=DejaVu Sans 12
TitleFont=DejaVu Sans 24
ImageDir=$themeDir
DialogHorizontalAlignment=.5
DialogVerticalAlignment=.382
TitleHorizontalAlignment=.5
TitleVerticalAlignment=.382
HorizontalAlignment=.5
VerticalAlignment=.72
WatermarkHorizontalAlignment=.5
WatermarkVerticalAlignment=.94
Transition=none
TransitionDuration=0.0
BackgroundStartColor=0x000000
BackgroundEndColor=0x000000
ProgressBarBackgroundColor=0x1e293b
ProgressBarForegroundColor=0x38bdf8
DialogClearsFirmwareBackground=true
MessageBelowAnimation=true

[boot-up]
UseEndAnimation=false
UseFirmwareBackground=true

[shutdown]
UseEndAnimation=false
UseFirmwareBackground=true

[reboot]
UseEndAnimation=false
UseFirmwareBackground=true

[updates]
SuppressMessages=true
ProgressBarShowPercentComplete=true
UseProgressBar=true
Title=Installing MinOS Update...
SubTitle=Do not turn off your computer

[system-upgrade]
SuppressMessages=true
ProgressBarShowPercentComplete=true
UseProgressBar=true
Title=Upgrading MinOS...
SubTitle=Do not turn off your computer

[firmware-upgrade]
SuppressMessages=true
ProgressBarShowPercentComplete=true
UseProgressBar=true
Title=Upgrading Firmware...
SubTitle=Do not turn off your computer

[system-reset]
SuppressMessages=true
ProgressBarShowPercentComplete=true
UseProgressBar=true
Title=Resetting MinOS...
SubTitle=Do not turn off your computer
EOF
  '';
in
{
  inherit
    themeName
    themePackage
    logoPng
    watermarkPng
    ;
}
