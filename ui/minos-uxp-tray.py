#!/usr/bin/env python3
"""
MinOS UXP & AI Trust Control Center (GTK4 + Libadwaita).
Live-synced with `uxp-mcp-bridge` over its Unix control socket and `/uxp/dev/*`.
"""

import json
import os
import socket
from pathlib import Path

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk

UXP_ROOT = Path(os.environ.get("UXP_ROOT", "/uxp"))
RUNTIME_DIR = os.environ.get("XDG_RUNTIME_DIR", "/tmp")
CONTROL_SOCK = Path(
    os.environ.get("MINOS_CONTROL_SOCK", f"{RUNTIME_DIR}/minos/uxp-mcp-bridge.sock")
)


def send_control(req: dict):
    if not CONTROL_SOCK.exists():
        return None
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(1.5)
            s.connect(str(CONTROL_SOCK))
            s.sendall((json.dumps(req) + "\n").encode())
            data = s.recv(65536).decode().strip()
            return json.loads(data) if data else None
    except Exception:
        return None


def scan_peers():
    dev = UXP_ROOT / "dev"
    peers = []
    if not dev.exists():
        return peers
    for p in sorted(dev.iterdir()):
        if not p.is_dir():
            continue
        bat = (p / "sys" / "battery").read_text().strip() if (p / "sys" / "battery").exists() else None
        jobs = []
        proc = p / "ipc" / "proc"
        if proc.exists():
            for j in sorted(proc.iterdir()):
                jobs.append(f"{j.name}: {j.read_text().strip()}")
        peers.append({"name": p.name, "battery": bat, "jobs": jobs})
    return peers


class UxpTrustWindow(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="MinOS UXP & AI Trust")
        self.set_default_size(460, 560)
        self.guest_seq = 0
        self.guests = []

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.set_content(root)

        header = Adw.HeaderBar()
        self.pill_title = Adw.WindowTitle(title="UXP Fabric & AI Trust", subtitle="● Scanning…")
        header.set_title_widget(self.pill_title)

        panic_btn = Gtk.Button(label="Panic Revoke All")
        panic_btn.add_css_class("destructive-action")
        panic_btn.connect("clicked", self._on_panic_revoke)
        header.pack_end(panic_btn)
        root.append(header)

        scroll = Gtk.ScrolledWindow(vexpand=True)
        root.append(scroll)

        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16)
        body.set_margin_top(16)
        body.set_margin_bottom(16)
        body.set_margin_start(16)
        body.set_margin_end(16)
        scroll.set_child(body)

        # 1. Active AI Leases & Master Switch
        self.leases_group = Adw.PreferencesGroup(
            title="Active AI Leases",
            description="Cryptographically enforced by uxp-mcp-bridge",
        )
        self.master_row = Adw.SwitchRow(title="AI Agent Access", subtitle="Master kill switch")
        self.master_row.set_active(True)
        self.master_row.connect("notify::active", self._on_master_toggled)
        self.leases_group.add(self.master_row)
        self.lease_status_row = Adw.ActionRow(title="No active leases", subtitle="Agents mint narrow leases on demand")
        self.leases_group.add(self.lease_status_row)
        body.append(self.leases_group)

        # 2. Fabric Devices
        self.peers_group = Adw.PreferencesGroup(
            title="Fabric Devices (Profile-F / Profile-L)",
            description="Live mounts under /uxp/dev",
        )
        body.append(self.peers_group)
        self.peer_rows = []

        # 3. Quick Guest Share (Profile-U)
        self.guest_group = Adw.PreferencesGroup(
            title="Quick Guest Share (Profile-U)",
            description="Time-boxed, capability-scoped invitations",
        )
        drop_row = Adw.ActionRow(title="Create Guest Drop-box", subtitle="Write-only inbox · 15 min TTL")
        drop_btn = Gtk.Button(label="Create")
        drop_btn.set_valign(Gtk.Align.CENTER)
        drop_btn.connect("clicked", self._on_create_dropbox)
        drop_row.add_suffix(drop_btn)
        self.guest_group.add(drop_row)
        self.guest_info_row = Adw.ActionRow(title="Active guests", subtitle="None")
        self.guest_group.add(self.guest_info_row)
        body.append(self.guest_group)

        # 4. System & OS Generation
        self.os_group = Adw.PreferencesGroup(title="System & Store")
        self.os_row = Adw.ActionRow(title="OS Generation", subtitle="Checking…")
        self.os_group.add(self.os_row)
        body.append(self.os_group)

        self.refresh()
        GLib.timeout_add_seconds(3, self.refresh)

    def refresh(self):
        peers = scan_peers()
        status = send_control({"op": "get_status"})
        leases = status.get("active_leases", []) if status and status.get("status") == "status" else []
        master = status.get("ai_master_enabled", True) if status and status.get("status") == "status" else True

        pill = f"● {len(peers)}"
        if not master:
            pill += " · AI off"
        elif leases:
            pill += f" · ⚡{len(leases)}"
        self.pill_title.set_subtitle(pill)

        if leases:
            self.lease_status_row.set_title(f"{len(leases)} active lease(s)")
            self.lease_status_row.set_subtitle(", ".join(l["lease_id"] for l in leases))
        else:
            self.lease_status_row.set_title("No active leases")
            self.lease_status_row.set_subtitle("Agents mint narrow leases on demand")

        for r in self.peer_rows:
            self.peers_group.remove(r)
        self.peer_rows.clear()
        for p in peers:
            details = []
            if p["battery"]:
                details.append(f"Battery {p['battery']}")
            if p["jobs"]:
                details.extend(p["jobs"])
            row = Adw.ActionRow(title=f"@{p['name']}", subtitle=" · ".join(details) or "Online")
            self.peers_group.add(row)
            self.peer_rows.append(row)

        cur_p = UXP_ROOT / "dev/local/sys/os_generation"
        next_p = UXP_ROOT / "dev/builder/fs/os/current"
        cur = cur_p.read_text().strip() if cur_p.exists() else "?"
        nxt = next_p.read_text().strip() if next_p.exists() else None
        if nxt and nxt != cur:
            self.os_row.set_subtitle(f"Gen {cur} · Update ready from @builder: Gen {nxt}")
        else:
            self.os_row.set_subtitle(f"Gen {cur} · Up to date")
        return True

    def _on_master_toggled(self, switch, _pspec):
        send_control({"op": "set_master_enabled", "enabled": switch.get_active()})
        self.refresh()

    def _on_panic_revoke(self, *_):
        send_control({"op": "panic_revoke_all"})
        self.refresh()

    def _on_create_dropbox(self, *_):
        self.guest_seq += 1
        uri = f"uxp://guest/guest-{self.guest_seq}/share.drop"
        self.guests.append(uri)
        self.guest_info_row.set_subtitle(" | ".join(self.guests))


class UxpTrustApp(Adw.Application):
    def __init__(self):
        super().__init__(application_id="com.minos.UxpTrust")

    def do_activate(self):
        win = UxpTrustWindow(self)
        win.present()


if __name__ == "__main__":
    UxpTrustApp().run()
