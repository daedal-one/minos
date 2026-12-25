//! Frameless edge-to-edge Linux `tty1` TUI screens for `minos-installer`.

use crate::qr;
use crate::sys::{
    self, Config, DiskInfo, HydrateProgress, INSTALL_LOG_PATH, InstallEvent, PreflightReport,
    TempKeyGuard,
};
use crate::term::{self, Color, Key, TermGuard, TuiGrid};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuiOutcome {
    Reboot,
    RebootFirmware,
    DropToShell,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Blocked,
    Disk,
    Recovery,
    Confirm,
    Installing,
    Complete,
    Error,
}

const SETUP_STEPS: &[(u8, &str)] = &[(1, "Target Disk"), (2, "Recovery Key"), (3, "Confirm")];

const INSTALL_STEPS: &[(u8, &str, u8)] = &[
    (1, "Partition", 10),
    (2, "Encrypt", 18),
    (3, "Secure Boot", 14),
    (4, "Hydrate OS", 46),
    (5, "Enroll", 12),
];

struct AppState {
    screen: Screen,
    generation: u64,
    preflight: PreflightReport,
    disks: Vec<DiskInfo>,
    excluded_disks: Vec<DiskInfo>,
    selected_disk: usize,
    recovery_key: String,
    qr_lines: Vec<String>,
    typed_last8: String,
    last8_mismatch: bool,
    confirm_btn: usize,  // 0 = Deploy, 1 = Cancel
    blocked_btn: usize,  // 0 = Reboot to UEFI Firmware, 1 = Rescue Shell
    complete_btn: usize, // 0 = Reboot Now, 1 = Rescue Shell
    install_step: u8,
    step_title: String,
    sub_label: String,
    sub_pct: u8,
    hydrate: Option<HydrateProgress>,
    logs: Vec<(&'static str, String)>,
    install_started_at: Option<Instant>,
    elapsed_final_secs: u64,
    toast: Option<(String, Color, Instant)>,
    error_message: String,
    auto_reboot: bool,
    blink_on: bool,
    last_blink: Instant,
}

impl AppState {
    fn selected_disk_info(&self) -> DiskInfo {
        self.disks
            .get(self.selected_disk)
            .cloned()
            .unwrap_or_else(|| DiskInfo {
                dev: "/dev/nvme0n1".into(),
                size: "?".into(),
                model: "Target Disk".into(),
                tran: String::new(),
                excluded_reason: None,
            })
    }

    fn last8(&self) -> &str {
        self.recovery_key.rsplit('-').next().unwrap_or("")
    }

    fn set_toast(&mut self, msg: impl Into<String>, color: Color) {
        self.toast = Some((msg.into(), color, Instant::now() + Duration::from_secs(3)));
    }

    fn push_log(&mut self, tag: &'static str, msg: String) {
        self.logs.push((tag, msg));
        if self.logs.len() > 6 {
            self.logs.remove(0);
        }
    }

    fn overall_pct(&self) -> u8 {
        if self.screen == Screen::Complete {
            return 100;
        }
        let mut done: u32 = 0;
        for &(id, _, w) in INSTALL_STEPS {
            if id < self.install_step {
                done += w as u32;
            } else if id == self.install_step {
                let frac = if id == 4 {
                    if let Some(ref h) = self.hydrate {
                        if h.total_bytes > 0 {
                            (h.done_bytes * 100 / h.total_bytes).min(100) as u32
                        } else if h.total_blobs > 0 {
                            (h.done_blobs * 100 / h.total_blobs).min(100) as u32
                        } else {
                            0
                        }
                    } else {
                        0
                    }
                } else {
                    self.sub_pct as u32
                };
                done += (w as u32 * frac) / 100;
            }
        }
        done.min(99) as u8
    }

    fn elapsed_secs(&self) -> u64 {
        if let Some(t) = self.install_started_at {
            t.elapsed().as_secs()
        } else {
            self.elapsed_final_secs
        }
    }
}

fn fmt_time(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

fn fmt_gib(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

fn draw_bar(
    g: &mut TuiGrid,
    row: usize,
    label: &str,
    label_col: Color,
    pct: u8,
    fill_col: Color,
    right_text: &str,
) {
    let cols = g.cols;
    let right_len = right_text.chars().count();
    let bar_w = cols.saturating_sub(16 + right_len).clamp(16, 60);
    let filled = ((pct.min(100) as usize) * bar_w) / 100;
    let empty = bar_w.saturating_sub(filled);

    g.put(row, 2, &format!("{label:<9}"), label_col, None, true);
    g.put(row, 11, "[", Color::Muted, None, false);
    g.put(row, 12, &"█".repeat(filled), fill_col, None, false);
    g.put(row, 12 + filled, &"░".repeat(empty), Color::Muted, None, false);
    g.put(row, 12 + bar_w, "]", Color::Muted, None, false);
    g.put(row, 14 + bar_w, right_text, Color::Slate, None, false);
}

fn render(app: &AppState, cols: usize, rows: usize) -> TuiGrid {
    let mut g = TuiGrid::new(cols, rows);
    let disk = app.selected_disk_info();

    // Row 0: Frameless Centered Single-Line Header
    let gen_str = format!("Generation {}", app.generation);
    let full_title = format!("MinOS  ·  Zero-Setup Appliance Installer  ·  {gen_str}");
    let hx = cols.saturating_sub(full_title.chars().count()) / 2;
    g.put(0, hx, "MinOS", Color::Cyan, None, true);
    g.put(0, hx + 5, "  ·  ", Color::Muted, None, false);
    g.put(0, hx + 10, "Zero-Setup Appliance Installer", Color::White, None, true);
    g.put(0, hx + 40, "  ·  ", Color::Muted, None, false);
    g.put(0, hx + 45, &gen_str, Color::Sky, None, false);

    // Row 1: Full-width divider
    g.hline(1, 0, cols, '─', Color::Muted, None);

    // Center stage content box width (clamped nicely for 80..120+ col consoles)
    let box_w = cols.saturating_sub(8).clamp(72, 88);
    let bx = cols.saturating_sub(box_w) / 2;

    match app.screen {
        Screen::Blocked => {
            let h = 14usize.min(rows.saturating_sub(6));
            let top = 4;
            g.draw_box(
                top,
                bx,
                box_w,
                h,
                Color::Rose,
                "PREFLIGHT CHECK FAILED — INSTALLATION STOPPED",
                Color::Rose,
                true,
                None,
            );
            g.put(
                top + 2,
                bx + 3,
                "MinOS requires a TPM 2.0 and UEFI firmware in Secure Boot Setup Mode.",
                Color::White,
                None,
                true,
            );
            let tpm_line = if app.preflight.tpm2_ok {
                ("[✓]", Color::Green, "TPM 2.0 Device (/dev/tpmrm0)   : Detected")
            } else {
                ("[✗]", Color::Rose, "TPM 2.0 Device (/dev/tpmrm0)   : Not detected")
            };
            g.put(top + 4, bx + 3, tpm_line.0, tpm_line.1, None, true);
            g.put(top + 4, bx + 7, tpm_line.2, tpm_line.1, None, false);

            let sb_line = if app.preflight.setup_mode_ok {
                ("[✓]", Color::Green, "UEFI Setup Mode (SetupMode=1)  : Active")
            } else {
                ("[✗]", Color::Rose, "UEFI Setup Mode (SetupMode=1)  : Not active (User Mode / Off)")
            };
            g.put(top + 5, bx + 3, sb_line.0, sb_line.1, None, true);
            g.put(top + 5, bx + 7, sb_line.2, sb_line.1, None, !app.preflight.setup_mode_ok);

            g.hline(top + 7, bx + 2, box_w - 4, '─', Color::Rose, None);
            g.put(top + 8, bx + 3, "How to fix:", Color::Amber, None, true);
            g.put(
                top + 9,
                bx + 3,
                "1. Press 'f' to reboot directly into UEFI firmware settings.",
                Color::Slate,
                None,
                false,
            );
            g.put(
                top + 10,
                bx + 3,
                "2. Clear / Reset Secure Boot keys to Setup Mode, save, and reboot USB.",
                Color::Slate,
                None,
                false,
            );
            g.put(
                top + 11,
                bx + 3,
                "3. No changes have been made to your disk.",
                Color::Muted,
                None,
                false,
            );

            let btn_y = (top + h + 1).min(rows.saturating_sub(4));
            let b1_x = bx + 6;
            let w1 = g.button(
                btn_y,
                b1_x,
                "f: Reboot to UEFI Firmware",
                app.blocked_btn == 0,
                Color::Indigo,
            );
            g.button(
                btn_y,
                b1_x + w1 + 4,
                "s: Rescue Shell",
                app.blocked_btn == 1,
                Color::Cyan,
            );
        }

        Screen::Disk => {
            g.center(3, "Select Target Internal Disk", Color::White, None, true);
            g.center(
                4,
                "Preflight OK: TPM 2.0 · UEFI Setup Mode · ML-DSA-65 Publisher Key",
                Color::Green,
                None,
                false,
            );

            let list_rows = app.disks.len() + app.excluded_disks.len().min(2);
            let h = (list_rows + 5).clamp(7, 13);
            g.draw_box(6, bx, box_w, h, Color::Indigo, "Detected Storage", Color::Sky, false, None);
            g.put(
                7,
                bx + 2,
                "DEVICE            MODEL                        SIZE      BUS",
                Color::Muted,
                None,
                false,
            );
            g.hline(8, bx + 1, box_w - 2, '─', Color::Muted, None);

            for (i, d) in app.disks.iter().enumerate() {
                let y = 9 + i;
                if y >= 6 + h - 1 {
                    break;
                }
                let sel = i == app.selected_disk;
                let prefix = if sel { "▸ " } else { "  " };
                let row_fg = if sel { Color::Cyan } else { Color::Slate };
                let model_clipped: String = d.model.chars().take(27).collect();
                let line = format!(
                    "{prefix}{:<16}  {:<27}  {:<8}  {}",
                    d.dev, model_clipped, d.size, d.tran
                );
                g.put(y, bx + 2, &line, row_fg, None, sel);
            }

            let ex_start = 9 + app.disks.len();
            for (j, ex) in app.excluded_disks.iter().take(2).enumerate() {
                let y = ex_start + j;
                if y >= 6 + h - 1 {
                    break;
                }
                let reason = ex.excluded_reason.as_deref().unwrap_or("Excluded");
                let model_clipped: String = ex.model.chars().take(22).collect();
                let line = format!(
                    "  {:<16}  {:<22}  {:<8}  [Excluded: {reason}]",
                    ex.dev, model_clipped, ex.size
                );
                g.put(y, bx + 2, &line, Color::Muted, None, false);
            }

            let note_y = (6 + h + 1).min(rows.saturating_sub(7));
            g.center(
                note_y,
                "MinOS creates a 1 GiB FAT32 ESP + LUKS2/XFS encrypted state partition.",
                Color::Muted,
                None,
                false,
            );
            let btn_y = (note_y + 2).min(rows.saturating_sub(5));
            let label = format!("Continue with {} ↵", disk.dev);
            let w1 = g.button(btn_y, bx + 12, &label, true, Color::Cyan);
            g.button(btn_y, bx + 12 + w1 + 4, "s: Rescue Shell", false, Color::Cyan);
        }

        Screen::Recovery => {
            let show_qr = cols >= 88 && rows >= 26 && !app.qr_lines.is_empty();
            let rx = if show_qr { 41 } else { bx };
            let rw = if show_qr {
                cols.saturating_sub(rx + 2).min(56)
            } else {
                box_w
            };

            if show_qr {
                for (i, line) in app.qr_lines.iter().enumerate() {
                    g.put(3 + i, 3, line, Color::Void, Some(Color::White), false);
                }
                g.put(21, 5, "Scan with phone · 256-bit LUKS2", Color::Muted, None, false);
            }

            g.put(3, rx, "SAVE YOUR RECOVERY KEY", Color::Amber, None, true);
            g.put(
                4,
                rx,
                "The only way in if firmware or Secure Boot keys change.",
                Color::Slate,
                None,
                false,
            );
            g.put(
                5,
                rx,
                "Auto-escrowed to your UXP Fabric on first-boot pairing.",
                Color::Muted,
                None,
                false,
            );

            let groups: Vec<&str> = app.recovery_key.split('-').collect();
            g.draw_box(7, rx, rw, 6, Color::Indigo, "LUKS2 Recovery Key (8×8)", Color::Cyan, false, None);
            if groups.len() == 8 {
                let row1 = format!("{}   {}   {}   {}", groups[0], groups[1], groups[2], groups[3]);
                let row2_prefix = format!("{}   {}   {}   ", groups[4], groups[5], groups[6]);
                g.put(9, rx + 3, &row1, Color::White, None, true);
                g.put(10, rx + 3, &row2_prefix, Color::White, None, true);
                g.put(
                    10,
                    rx + 3 + row2_prefix.len(),
                    groups[7],
                    Color::Void,
                    Some(Color::Amber),
                    true,
                );
            } else {
                g.put(9, rx + 3, &app.recovery_key, Color::Amber, None, true);
            }

            let last8 = app.last8();
            let matched = app.typed_last8.eq_ignore_ascii_case(last8) && !last8.is_empty();
            g.put(14, rx, "Type the last 8 characters (", Color::Slate, None, false);
            g.put(14, rx + 28, last8, Color::Amber, None, true);
            g.put(14, rx + 28 + last8.len(), ") to confirm:", Color::Slate, None, false);

            let input_w = 34.min(rw);
            let border_col = if matched {
                Color::Green
            } else if app.last8_mismatch {
                Color::Rose
            } else {
                Color::Cyan
            };
            g.draw_box(15, rx, input_w, 3, border_col, "", Color::White, false, None);
            g.put(16, rx + 2, "> ", Color::Cyan, None, true);
            g.put(16, rx + 4, &app.typed_last8, Color::White, None, true);
            let typed_len = app.typed_last8.len();
            if !matched && app.blink_on {
                g.put(16, rx + 4 + typed_len, "█", Color::Cyan, None, false);
            }
            let status_txt = if matched {
                "[✓ OK]".to_string()
            } else {
                format!("[{typed_len}/8]")
            };
            g.put(
                16,
                rx + input_w.saturating_sub(status_txt.chars().count() + 2),
                &status_txt,
                if matched { Color::Green } else { Color::Muted },
                None,
                matched,
            );

            if app.last8_mismatch {
                g.put(18, rx, "That does not match the last 8 characters.", Color::Rose, None, false);
            }

            let btn_y = 20;
            let w_back = if app.disks.len() > 1 {
                g.button(btn_y, rx, "Esc: Back", false, Color::Cyan) + 3
            } else {
                0
            };
            g.button(
                btn_y,
                rx + w_back,
                "Enter: Confirm Key Saved",
                matched,
                Color::Green,
            );
        }

        Screen::Confirm => {
            g.draw_box(
                3,
                bx,
                box_w,
                9,
                Color::Indigo,
                "Deployment Plan — Ready to Write",
                Color::White,
                false,
                None,
            );
            let target_val = format!("{} ({} · {})", disk.dev, disk.size, disk.model);
            let gen_val = format!("Generation {} (OS Publisher ML-DSA-65 verified)", app.generation);
            let rows_kv = [
                ("Target Disk", target_val.as_str(), Color::White, true),
                ("Partitions", "p1: 1 GiB FAT32 ESP   p2: Remaining LUKS2 / XFS (reflink=1)", Color::Slate, false),
                ("Disk Security", "Argon2id + TPM 2.0 PCR 7 (sealed on first boot)", Color::Slate, false),
                ("Secure Boot", "On-device PK / KEK / db keygen → UEFI NVRAM enroll", Color::Slate, false),
                ("OS Payload", gen_val.as_str(), Color::Sky, false),
            ];
            for (i, (k, v, col, bold)) in rows_kv.iter().enumerate() {
                g.put(5 + i, bx + 3, &format!("{k:<14}:"), Color::Muted, None, false);
                let clipped: String = v.chars().take(box_w.saturating_sub(22)).collect();
                g.put(5 + i, bx + 19, &clipped, *col, None, *bold);
            }

            g.draw_box(13, bx, box_w, 4, Color::Amber, "WARNING", Color::Amber, true, None);
            let warn1 = format!("ALL EXISTING DATA ON {} WILL BE PERMANENTLY ERASED", disk.dev);
            g.center_in(14, bx + 1, box_w - 2, &warn1, Color::Amber, None, true);
            g.center_in(
                15,
                bx + 1,
                box_w - 2,
                "Once deployment starts, Ctrl+C / Ctrl+Z are locked until Step 5 completes.",
                Color::Slate,
                None,
                false,
            );

            let deploy_lbl = format!("Deploy MinOS to {} ↵", disk.dev);
            let w1 = g.button(19, bx + 10, &deploy_lbl, app.confirm_btn == 0, Color::Amber);
            g.button(
                19,
                bx + 10 + w1 + 4,
                "Cancel (Shell)",
                app.confirm_btn == 1,
                Color::Cyan,
            );
        }

        Screen::Installing => {
            let step_hdr = format!("Step {}/5 · {}", app.install_step, app.step_title);
            g.draw_box(3, bx, box_w, 7, Color::Cyan, &step_hdr, Color::White, false, None);

            match app.install_step {
                1 => {
                    g.put(5, bx + 3, &format!("Creating fresh GPT layout on {}:", disk.dev), Color::Slate, None, false);
                    g.put(6, bx + 3, "p1: 1 GiB FAT32 ESP (MINOS-ESP)", Color::Cyan, None, true);
                    g.put(7, bx + 3, "p2: Remaining LUKS2 + XFS reflink=1 (MINOS-STATE)", Color::Indigo, None, true);
                }
                2 => {
                    g.put(5, bx + 3, "Cipher   : aes-xts-plain64 (LUKS2 · Argon2id)", Color::White, None, false);
                    g.put(6, bx + 3, "Keyslots : Slot 0 Recovery Key + Slot 1 One-Boot Transition", Color::Violet, None, false);
                    g.put(7, bx + 3, &format!("Task     : {}", app.sub_label), Color::Sky, None, false);
                }
                3 => {
                    g.put(5, bx + 3, "Generating unique on-device UEFI Secure Boot PK / KEK / db keys", Color::White, None, false);
                    g.put(6, bx + 3, "Installing systemd-boot & PE-signing with device db.key", Color::Sky, None, false);
                    g.put(7, bx + 3, "Private keys stay inside encrypted /mnt/state", Color::Muted, None, false);
                }
                4 => {
                    g.put(5, bx + 3, "Signature : ML-DSA-65 Publisher Verified (publisher.pub)", Color::Green, None, true);
                    g.put(6, bx + 3, "Integrity : BLAKE3 streaming verification + device db.key PE-signing", Color::Cyan, None, false);
                    if let Some(ref h) = app.hydrate {
                        let mb_s = h.rate_bps as f64 / (1024.0 * 1024.0);
                        let line = format!(
                            "Progress  : {}/{} blobs  ·  {}/{} GiB  ·  {mb_s:.1} MiB/s",
                            h.done_blobs,
                            h.total_blobs,
                            fmt_gib(h.done_bytes),
                            fmt_gib(h.total_bytes),
                        );
                        g.put(7, bx + 3, &line, Color::White, None, true);
                    } else {
                        g.put(7, bx + 3, "Progress  : Verifying release manifest & EROFS image...", Color::Sky, None, false);
                    }
                }
                _ => {
                    g.put(5, bx + 3, "Enrolling device db / KEK / PK into UEFI NVRAM", Color::Cyan, None, true);
                    g.put(6, bx + 3, "Writing hardened loader.conf (editor no, timeout 0)", Color::Slate, None, false);
                    g.put(7, bx + 3, "Syncing NVMe write caches...", Color::Sky, None, false);
                }
            }

            let log_top = 11;
            let log_h = rows.saturating_sub(log_top + 9).clamp(5, 10);
            g.draw_box(
                log_top,
                bx,
                box_w,
                log_h,
                Color::Muted,
                &format!("Activity Log ({INSTALL_LOG_PATH})"),
                Color::Slate,
                false,
                None,
            );
            let max_lines = log_h.saturating_sub(2);
            let skip = app.logs.len().saturating_sub(max_lines);
            for (i, (tag, msg)) in app.logs.iter().skip(skip).enumerate() {
                let y = log_top + 1 + i;
                let col = match *tag {
                    "OK" => Color::Green,
                    "LOCK" => Color::Amber,
                    "ERR" => Color::Rose,
                    _ => Color::Cyan,
                };
                g.put(y, bx + 2, &format!("[{tag:<4}]"), col, None, true);
                let clipped: String = msg.chars().take(box_w.saturating_sub(11)).collect();
                g.put(y, bx + 9, &clipped, Color::Slate, None, false);
            }
        }

        Screen::Complete => {
            let show_qr = cols >= 88 && rows >= 28 && !app.qr_lines.is_empty();
            let rx = if show_qr { 41 } else { bx };
            let rw = if show_qr {
                cols.saturating_sub(rx + 2).min(56)
            } else {
                box_w
            };

            if show_qr {
                for (i, line) in app.qr_lines.iter().enumerate() {
                    g.put(3 + i, 3, line, Color::Void, Some(Color::White), false);
                }
                g.put(21, 5, "Offline backup QR · LUKS2 Key", Color::Muted, None, false);
            }

            g.draw_box(3, rx, rw, 3, Color::Green, "", Color::Green, false, None);
            let ok_msg = format!("✓ MinOS Generation {} deployed to {}!", app.generation, disk.dev);
            g.put(4, rx + 2, &ok_msg, Color::Green, None, true);

            let groups: Vec<&str> = app.recovery_key.split('-').collect();
            g.draw_box(7, rx, rw, 5, Color::Indigo, "LUKS2 Recovery Key", Color::Cyan, false, None);
            if groups.len() == 8 {
                g.put(9, rx + 3, &groups[0..4].join("-"), Color::Amber, None, true);
                g.put(10, rx + 3, &groups[4..8].join("-"), Color::Amber, None, true);
            } else {
                g.put(9, rx + 3, &app.recovery_key, Color::Amber, None, true);
            }

            g.put(13, rx, "Next Steps:", Color::White, None, true);
            g.put(14, rx, "1. Unplug the USB installer stick now.", Color::Cyan, None, false);
            g.put(15, rx, "2. Confirm Secure Boot is ON in UEFI firmware.", Color::Slate, None, false);
            g.put(16, rx, "3. First boot seals TPM 2.0 PCR 7, shreds the", Color::Slate, None, false);
            g.put(17, rx, "   one-boot key, and opens COSMIC onboarding.", Color::Slate, None, false);

            let w1 = if app.auto_reboot {
                g.button(19, rx, "Enter: Reboot Now", app.complete_btn == 0, Color::Green) + 3
            } else {
                0
            };
            g.button(
                19,
                rx + w1,
                "s: Rescue Shell",
                !app.auto_reboot || app.complete_btn == 1,
                Color::Cyan,
            );
        }

        Screen::Error => {
            g.draw_box(
                4,
                bx,
                box_w,
                12,
                Color::Rose,
                "INSTALLATION FAILED",
                Color::Rose,
                true,
                None,
            );
            let max_w = box_w.saturating_sub(6);
            for (i, chunk) in app
                .error_message
                .as_bytes()
                .chunks(max_w.max(1))
                .take(6)
                .enumerate()
            {
                let s = String::from_utf8_lossy(chunk);
                g.put(6 + i, bx + 3, &s, Color::White, None, i == 0);
            }
            g.put(
                13,
                bx + 3,
                &format!("Full log saved at {INSTALL_LOG_PATH}. Mounts & LUKS cleaned up."),
                Color::Muted,
                None,
                false,
            );
            g.button(18, bx + 3, "Enter / s: Drop to Rescue Shell", true, Color::Rose);
        }
    }

    // -------------------------------------------------------------------------
    // BOTTOM-DOCKED STEPPER & PROGRESS AREA
    // -------------------------------------------------------------------------
    let keybar_row = rows.saturating_sub(1);
    let keydiv_row = rows.saturating_sub(2);

    match app.screen {
        Screen::Disk | Screen::Recovery | Screen::Confirm => {
            let div_row = rows.saturating_sub(4);
            let step_row = rows.saturating_sub(3);
            g.hline(div_row, 0, cols, '─', Color::Muted, None);

            let cur_setup: u8 = match app.screen {
                Screen::Disk => 1,
                Screen::Recovery => 2,
                _ => 3,
            };
            let total_len: usize = SETUP_STEPS
                .iter()
                .enumerate()
                .map(|(i, (id, lbl))| 4 + format!("{id}. {lbl}").len() + if i < 2 { 7 } else { 0 })
                .sum();
            let mut sx = cols.saturating_sub(total_len) / 2;
            for (i, &(id, lbl)) in SETUP_STEPS.iter().enumerate() {
                let done = id < cur_setup;
                let cur = id == cur_setup;
                let icon = if done { "[✓]" } else if cur { "[●]" } else { "[ ]" };
                let ic = if done { Color::Green } else if cur { Color::Cyan } else { Color::Muted };
                let lc = if done { Color::Green } else if cur { Color::White } else { Color::Muted };
                g.put(step_row, sx, icon, ic, None, cur);
                sx += 4;
                let text = format!("{id}. {lbl}");
                g.put(step_row, sx, &text, lc, None, cur);
                sx += text.len();
                if i < SETUP_STEPS.len() - 1 {
                    let rail = if done { " ━━━━━ " } else { " ───── " };
                    g.put(step_row, sx, rail, if done { Color::Green } else { Color::Muted }, None, false);
                    sx += 7;
                }
            }
        }
        Screen::Installing | Screen::Complete => {
            let dock_top = rows.saturating_sub(7);
            g.hline(dock_top, 0, cols, '─', Color::Muted, None);

            let active_step = if app.screen == Screen::Complete {
                6
            } else {
                app.install_step
            };
            let mut sx = 3usize;
            for (i, &(id, short, _)) in INSTALL_STEPS.iter().enumerate() {
                let done = id < active_step;
                let cur = id == active_step;
                let icon = if done { "[✓]" } else if cur { "[●]" } else { "[ ]" };
                let ic = if done { Color::Green } else if cur { Color::Cyan } else { Color::Muted };
                let lc = if done { Color::Green } else if cur { Color::White } else { Color::Muted };
                g.put(dock_top + 1, sx, icon, ic, None, cur);
                sx += 4;
                let lbl = format!("{id}.{short}");
                g.put(dock_top + 1, sx, &lbl, lc, None, cur);
                sx += lbl.len() + 1;
                if i < INSTALL_STEPS.len() - 1 {
                    let rail = if done { "━━━" } else { "───" };
                    g.put(dock_top + 1, sx, rail, if done { Color::Green } else { Color::Muted }, None, false);
                    sx += 4;
                }
            }

            // Primary Overall Progress Bar
            let pct = app.overall_pct();
            let right = if app.screen == Screen::Complete {
                format!("100%  Done ({})", fmt_time(app.elapsed_secs()))
            } else {
                format!("{pct:>3}%  Elapsed {}", fmt_time(app.elapsed_secs()))
            };
            draw_bar(
                &mut g,
                dock_top + 3,
                "Overall",
                Color::White,
                pct,
                if app.screen == Screen::Complete { Color::Green } else { Color::Cyan },
                &right,
            );

            // Doubled Secondary Progress Bar (during Step 2 Format or Step 4 Blob Hydration)
            if app.screen == Screen::Installing && app.install_step == 4 {
                if let Some(ref h) = app.hydrate {
                    let sub_pct = if h.total_bytes > 0 {
                        ((h.done_bytes * 100) / h.total_bytes).min(100) as u8
                    } else if h.total_blobs > 0 {
                        ((h.done_blobs * 100) / h.total_blobs).min(100) as u8
                    } else {
                        0
                    };
                    let mb_s = h.rate_bps as f64 / (1024.0 * 1024.0);
                    let meta = format!(
                        "{sub_pct:>3}%  {}/{}G {mb_s:.0}MB/s ({}/{})",
                        fmt_gib(h.done_bytes),
                        fmt_gib(h.total_bytes),
                        h.done_blobs,
                        h.total_blobs
                    );
                    draw_bar(&mut g, dock_top + 4, "Blobs", Color::Indigo, sub_pct, Color::Indigo, &meta);
                }
            } else if app.screen == Screen::Installing && app.install_step == 2 {
                let meta = format!("{:>3}%  {}", app.sub_pct, app.sub_label);
                draw_bar(&mut g, dock_top + 4, "Format", Color::Violet, app.sub_pct, Color::Violet, &meta);
            }
        }
        Screen::Blocked | Screen::Error => {}
    }

    // Toast overlay (just above keybar divider)
    if let Some((ref msg, col, until)) = app.toast
        && Instant::now() < until
    {
        let toast_row = keydiv_row.saturating_sub(1);
        g.fill(toast_row, 0, cols, 1, Color::Void, col);
        g.put(toast_row, 2, msg, col, None, true);
    }

    // Bottom Keybind / Lock Legend Bar
    g.hline(keydiv_row, 0, cols, '─', Color::Muted, None);
    match app.screen {
        Screen::Installing => {
            g.put(keybar_row, 2, "[LOCKED]", Color::Amber, None, true);
            g.put(
                keybar_row,
                11,
                "Ctrl+C / Ctrl+\\ / Ctrl+Z disabled until Step 5 completes",
                Color::Slate,
                None,
                false,
            );
            let right = format!("Elapsed {}", fmt_time(app.elapsed_secs()));
            g.put(keybar_row, cols.saturating_sub(right.len() + 2), &right, Color::Muted, None, false);
        }
        Screen::Complete => {
            g.put(
                keybar_row,
                2,
                "Enter: Reboot   s: Rescue Shell   Ctrl+C: Exit to Shell",
                Color::Slate,
                None,
                false,
            );
            let right = "Synced · Safe to unplug USB";
            g.put(keybar_row, cols.saturating_sub(right.len() + 2), right, Color::Green, None, false);
        }
        Screen::Blocked => {
            g.put(keybar_row, 2, "f: Reboot to UEFI Firmware   s: Rescue Shell", Color::Slate, None, false);
            let right = "No changes made to disk";
            g.put(keybar_row, cols.saturating_sub(right.len() + 2), right, Color::Muted, None, false);
        }
        Screen::Error => {
            g.put(keybar_row, 2, "Enter / s: Drop to Rescue Shell", Color::Slate, None, false);
        }
        _ => {
            g.put(
                keybar_row,
                2,
                "↑↓ Navigate   Enter Confirm   s Rescue Shell   Ctrl+C Cancel",
                Color::Slate,
                None,
                false,
            );
            let right = "Disk untouched";
            g.put(keybar_row, cols.saturating_sub(right.len() + 2), right, Color::Muted, None, false);
        }
    }

    g
}

pub fn run_tui(cfg: Config) -> Result<TuiOutcome, String> {
    let preflight = sys::check_preflight();
    let generation = sys::read_bundled_generation(&cfg.repo_dir, &cfg.system);

    let (disks, excluded_disks) = if let Some(ref explicit) = cfg.disk {
        if !sys::is_block_device(std::path::Path::new(explicit)) {
            return Err(format!("Error: {explicit} is not a block device."));
        }
        (vec![sys::describe_disk(explicit)], Vec::new())
    } else if preflight.ok {
        sys::discover_disks()
    } else {
        (Vec::new(), Vec::new())
    };

    if preflight.ok && disks.is_empty() {
        return Err("No target internal disk detected.".into());
    }
    if preflight.ok && !cfg.repo_dir.join("publisher.pub").is_file() {
        return Err(format!(
            "Error: missing OS Release Publisher key {}/publisher.pub.",
            cfg.repo_dir.display()
        ));
    }

    let mut keys = if preflight.ok {
        Some(TempKeyGuard::new()?)
    } else {
        None
    };
    let recovery_key = if let Some(ref k) = keys {
        sys::generate_recovery_key(&k.pass_file)?
    } else {
        String::new()
    };
    let qr_lines = if !recovery_key.is_empty() {
        qr::render_half_blocks(&recovery_key).unwrap_or_default()
    } else {
        Vec::new()
    };

    let initial_screen = if !preflight.ok {
        Screen::Blocked
    } else if disks.len() > 1 {
        Screen::Disk
    } else {
        Screen::Recovery
    };

    let mut app = AppState {
        screen: initial_screen,
        generation,
        preflight,
        disks,
        excluded_disks,
        selected_disk: 0,
        recovery_key,
        qr_lines,
        typed_last8: String::new(),
        last8_mismatch: false,
        confirm_btn: 0,
        blocked_btn: 0,
        complete_btn: 0,
        install_step: 1,
        step_title: String::new(),
        sub_label: String::new(),
        sub_pct: 0,
        hydrate: None,
        logs: Vec::new(),
        install_started_at: None,
        elapsed_final_secs: 0,
        toast: None,
        error_message: String::new(),
        auto_reboot: cfg.auto_reboot,
        blink_on: true,
        last_blink: Instant::now(),
    };

    let term = TermGuard::enter().map_err(|e| format!("failed to enter raw TTY: {e}"))?;
    let mut worker_rx: Option<mpsc::Receiver<InstallEvent>> = None;
    let mut worker_handle: Option<std::thread::JoinHandle<()>> = None;

    let outcome = loop {
        // Drain background install events
        if let Some(ref rx) = worker_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    InstallEvent::StepStarted { step, title } => {
                        app.install_step = step;
                        app.step_title = title;
                        app.sub_pct = 0;
                        app.sub_label.clear();
                    }
                    InstallEvent::StepSubProgress { label, pct } => {
                        app.sub_label = label;
                        app.sub_pct = pct;
                    }
                    InstallEvent::Hydrate(h) => {
                        app.hydrate = Some(h);
                    }
                    InstallEvent::Log { tag, msg } => {
                        app.push_log(tag, msg);
                    }
                    InstallEvent::StepDone { msg } => {
                        app.push_log("OK", msg);
                    }
                    InstallEvent::Finished => {
                        app.elapsed_final_secs = app.elapsed_secs();
                        app.install_started_at = None;
                        term::set_signals_locked(false);
                        term.flush_input();
                        app.screen = Screen::Complete;
                    }
                    InstallEvent::Failed(err) => {
                        app.elapsed_final_secs = app.elapsed_secs();
                        app.install_started_at = None;
                        term::set_signals_locked(false);
                        term.flush_input();
                        app.error_message = err;
                        app.screen = Screen::Error;
                    }
                }
            }
        }

        if app.screen == Screen::Recovery && app.last_blink.elapsed() >= Duration::from_millis(550) {
            app.blink_on = !app.blink_on;
            app.last_blink = Instant::now();
        }

        let (cols, rows) = term::terminal_size();
        let grid = render(&app, cols, rows);
        term.draw(&grid);

        if let Some(key) = term.read_key() {
            match app.screen {
                Screen::Installing => match key {
                    Key::CtrlC | Key::CtrlZ | Key::CtrlBackslash => {
                        app.set_toast(
                            "▲ INTERRUPT IGNORED — Ctrl+C is locked until Step 5 completes!",
                            Color::Amber,
                        );
                    }
                    _ => {}
                },

                Screen::Blocked => match key {
                    Key::CtrlC | Key::Char('s') | Key::Char('S') => break TuiOutcome::DropToShell,
                    Key::Char('f') | Key::Char('F') => break TuiOutcome::RebootFirmware,
                    Key::Left | Key::Right | Key::Tab => app.blocked_btn = 1 - app.blocked_btn,
                    Key::Enter => {
                        if app.blocked_btn == 0 {
                            break TuiOutcome::RebootFirmware;
                        } else {
                            break TuiOutcome::DropToShell;
                        }
                    }
                    _ => {}
                },

                Screen::Disk => match key {
                    Key::CtrlC | Key::Char('s') | Key::Char('S') => break TuiOutcome::DropToShell,
                    Key::Up => {
                        app.selected_disk = app.selected_disk.saturating_sub(1);
                    }
                    Key::Down => {
                        if app.selected_disk + 1 < app.disks.len() {
                            app.selected_disk += 1;
                        }
                    }
                    Key::Enter => app.screen = Screen::Recovery,
                    _ => {}
                },

                Screen::Recovery => match key {
                    Key::CtrlC => break TuiOutcome::DropToShell,
                    Key::Esc if app.disks.len() > 1 => app.screen = Screen::Disk,
                    Key::Backspace => {
                        app.typed_last8.pop();
                        app.last8_mismatch = false;
                    }
                    Key::Enter => {
                        if app.typed_last8.eq_ignore_ascii_case(app.last8()) {
                            app.last8_mismatch = false;
                            app.screen = Screen::Confirm;
                        } else {
                            app.last8_mismatch = true;
                        }
                    }
                    Key::Char(c) if c.is_ascii_alphanumeric() && app.typed_last8.len() < 8 => {
                        app.typed_last8.push(c.to_ascii_lowercase());
                        app.last8_mismatch = false;
                    }
                    _ => {}
                },

                Screen::Confirm => match key {
                    Key::CtrlC | Key::Char('s') | Key::Char('S') => break TuiOutcome::DropToShell,
                    Key::Esc => app.screen = Screen::Recovery,
                    Key::Left | Key::Right | Key::Tab => app.confirm_btn = 1 - app.confirm_btn,
                    Key::Enter => {
                        if app.confirm_btn == 1 {
                            break TuiOutcome::DropToShell;
                        }
                        // Enter mid-flight locked install!
                        term::set_signals_locked(true);
                        app.screen = Screen::Installing;
                        app.install_started_at = Some(Instant::now());
                        app.push_log(
                            "LOCK",
                            "Signals INT/QUIT/TSTP/HUP set to SIG_IGN; TTY locked".into(),
                        );

                        let (tx, rx) = mpsc::channel();
                        worker_rx = Some(rx);
                        let cfg_clone = cfg.clone();
                        let disk_dev = app.selected_disk_info().dev;
                        let mut moved_keys = keys.take().expect("keys present");
                        worker_handle = Some(std::thread::spawn(move || {
                            if let Err(err) =
                                sys::execute_install(&cfg_clone, &disk_dev, &mut moved_keys, Some(&tx))
                            {
                                let _ = tx.send(InstallEvent::Failed(err));
                            }
                        }));
                    }
                    _ => {}
                },

                Screen::Complete => match key {
                    Key::CtrlC | Key::Char('s') | Key::Char('S') => break TuiOutcome::DropToShell,
                    Key::Left | Key::Right | Key::Tab if app.auto_reboot => {
                        app.complete_btn = 1 - app.complete_btn;
                    }
                    Key::Enter => {
                        if app.auto_reboot && app.complete_btn == 0 {
                            break TuiOutcome::Reboot;
                        } else {
                            break TuiOutcome::DropToShell;
                        }
                    }
                    _ => {}
                },

                Screen::Error => match key {
                    Key::CtrlC | Key::Enter | Key::Char('s') | Key::Char('S') => {
                        break TuiOutcome::Failed;
                    }
                    _ => {}
                },
            }
        }
    };

    if let Some(h) = worker_handle {
        let _ = h.join();
    }
    term::set_signals_locked(false);
    drop(term);
    Ok(outcome)
}
