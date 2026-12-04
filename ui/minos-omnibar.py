#!/usr/bin/env python3
"""
MinOS Unified Launcher + 3-Step LLM Onboarding + Draggable WorkingOrb (GTK4 + Libadwaita).
Talks directly to `~/.config/minos/agent.json` and `minos-launcher --ask` / `uxp-mcp-bridge`.
"""

import json
import os
import stat
import subprocess
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, GLib, Gtk

CONFIG_PATH = Path.home() / ".config" / "minos" / "agent.json"

PROVIDERS = {
    "gemini": {
        "name": "Google Gemini",
        "model": "gemini-2.5-flash",
        "base_url": "https://generativelanguage.googleapis.com",
        "hint": "Get a key at aistudio.google.com",
    },
    "claude": {
        "name": "Anthropic Claude",
        "model": "claude-sonnet-4-20250514",
        "base_url": "https://api.anthropic.com",
        "hint": "Get a key at console.anthropic.com",
    },
    "open_ai_compatible": {
        "name": "OpenAI / Compatible",
        "model": "gpt-4o-mini",
        "base_url": "https://api.openai.com/v1",
        "hint": "Works with OpenAI, OpenRouter, or local Ollama",
    },
}

CSS = b"""
.minos-bar {
    border-radius: 18px;
    padding: 16px;
}
.enter-pill {
    background: alpha(@accent_bg_color, 0.18);
    color: @accent_color;
    border-radius: 999px;
    padding: 4px 12px;
    font-weight: 600;
    font-size: 12px;
}
.scope-chip {
    background: alpha(@window_fg_color, 0.08);
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 12px;
}
.working-orb {
    background: @accent_bg_color;
    color: @accent_fg_color;
    border-radius: 999px;
    min-width: 46px;
    min-height: 46px;
    font-weight: 700;
}
.step-badge {
    background: alpha(@accent_bg_color, 0.15);
    color: @accent_color;
    border-radius: 999px;
    padding: 2px 10px;
    font-weight: 700;
    font-size: 11px;
}
"""


def load_config():
    if not CONFIG_PATH.exists():
        return None
    try:
        return json.loads(CONFIG_PATH.read_text())
    except Exception:
        return None


def save_config(cfg):
    CONFIG_PATH.parent.mkdir(parents=True, exist_ok=True)
    CONFIG_PATH.write_text(json.dumps(cfg, indent=2))
    os.chmod(CONFIG_PATH, stat.S_IRUSR | stat.S_IWUSR)


def classify_hint(query: str) -> tuple[str, list[str]]:
    q = query.strip()
    if not q:
        return ("↵ Type an app, command, or question", [])
    lower = q.lower()
    chips = []
    for tok in q.split():
        if tok.startswith("@"):
            chips.append(tok)
        elif tok.startswith("!"):
            chips.append(tok)
        elif tok.startswith("ux://") or tok.startswith("/uxp/"):
            chips.append(tok)
    if lower.startswith(("call ", "dial ")):
        return ("↵ Call via @phone (confirm)", chips or ["@phone", "comms"])
    if lower.startswith(("text ", "message ")):
        return ("↵ Send message via @phone (confirm)", chips or ["@phone", "comms"])
    if "brightness" in lower:
        return ("↵ Set brightness", chips or ["local", "sys"])
    if "volume" in lower or lower.startswith(("mute", "unmute")):
        return ("↵ Adjust audio", chips or ["local", "sys"])
    if any(k in lower for k in ("pause", "resume", "next track", "play ")):
        return ("↵ Media control", chips or ["local", "sys"])
    if any(k in lower for k in ("build", "running", "battery", "devices")):
        return ("↵ Check UXP fabric", chips or ["fabric", "read-only"])
    if "calendar" in lower or "timer" in lower:
        return ("↵ Personal assistant (PIM)", chips or ["pim"])
    if any(k in lower for k in ("!photocraft", "!vectorcraft", "!wordcraft", "!pdfcraft")):
        return ("↵ Run Craft MCP", chips or ["craft"])
    return ("↵ Ask MinOS", chips or ["general · zero-cap"])


class WorkingOrbWindow(Gtk.Window):
    """Tiny floating orb shown while MinOS is executing a background task."""

    def __init__(self, app, on_expand):
        super().__init__(application=app, title="MinOS Working")
        self.set_decorated(False)
        self.set_resizable(False)
        self.set_default_size(56, 56)

        btn = Gtk.Button(label="⚡")
        btn.add_css_class("working-orb")
        btn.set_tooltip_text("MinOS is working — click to expand")
        btn.connect("clicked", lambda *_: on_expand())
        self.set_child(btn)


class MinosOmnibarWindow(Adw.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="MinOS")
        self.set_default_size(640, 260)
        self.pending_query = None
        self.selected_provider = "gemini"
        self.orb = None

        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.set_content(outer)

        header = Adw.HeaderBar()
        header.set_title_widget(Adw.WindowTitle(title="MinOS", subtitle="Unified Launcher · AI · UXP Fabric"))
        setup_btn = Gtk.Button(label="AI Setup")
        setup_btn.connect("clicked", lambda *_: self.show_onboarding())
        header.pack_end(setup_btn)
        outer.append(header)

        self.stack = Gtk.Stack()
        self.stack.set_transition_type(Gtk.StackTransitionType.CROSSFADE)
        self.stack.set_vexpand(True)
        outer.append(self.stack)

        self._build_omnibar_page()
        self._build_onboarding_page()

        if load_config() is None:
            self.show_onboarding()
        else:
            self.stack.set_visible_child_name("omnibar")

    def _build_omnibar_page(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        box.set_margin_top(16)
        box.set_margin_bottom(16)
        box.set_margin_start(18)
        box.set_margin_end(18)

        # Input row: Entry + Enter Hint Pill + Mic Button
        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.entry = Gtk.Entry()
        self.entry.set_hexpand(True)
        self.entry.set_placeholder_text("Open an app, control a device, check @builder, or ask anything…")
        self.entry.connect("changed", self._on_query_changed)
        self.entry.connect("activate", self._on_submit)
        row.append(self.entry)

        self.mic_btn = Gtk.Button(icon_name="audio-input-microphone-symbolic")
        self.mic_btn.set_tooltip_text("Voice input (local-first with automatic UXP offload)")
        self.mic_btn.connect("clicked", self._on_mic_clicked)
        row.append(self.mic_btn)
        box.append(row)

        # Explicit EnterAction hint + scope chips
        meta_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.enter_pill = Gtk.Label(label="↵ Type an app, command, or question")
        self.enter_pill.add_css_class("enter-pill")
        meta_row.append(self.enter_pill)

        self.chips_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        meta_row.append(self.chips_box)
        box.append(meta_row)

        # Quick example pills
        ex_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        for sample in (
            "is the build on @builder done?",
            "pause music on @laptop",
            "call Mom",
            "brightness 70%",
        ):
            b = Gtk.Button(label=sample)
            b.add_css_class("flat")
            b.connect("clicked", lambda _btn, s=sample: self._fill_and_focus(s))
            ex_row.append(b)
        box.append(ex_row)

        # Action / Output Card
        self.output_card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        self.output_card.set_visible(False)

        self.status_label = Gtk.Label(xalign=0)
        self.status_label.set_wrap(True)
        self.output_card.append(self.status_label)

        btn_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.collapse_orb_btn = Gtk.Button(label="Minimize to Working Orb")
        self.collapse_orb_btn.connect("clicked", lambda *_: self._minimize_to_orb())
        btn_bar.append(self.collapse_orb_btn)
        self.output_card.append(btn_bar)

        box.append(self.output_card)
        self.stack.add_named(box, "omnibar")

    def _build_onboarding_page(self):
        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        box.set_margin_top(16)
        box.set_margin_bottom(16)
        box.set_margin_start(22)
        box.set_margin_end(22)
        scroll.set_child(box)

        title = Gtk.Label(label="Welcome to MinOS AI", xalign=0)
        title.add_css_class("title-2")
        box.append(title)

        sub = Gtk.Label(
            label="Connect an API provider once. Your key stays private (0600) in ~/.config/minos/agent.json, and every device action is gated by UXP capability leases.",
            xalign=0,
        )
        sub.set_wrap(True)
        sub.add_css_class("dim-label")
        box.append(sub)

        # Step 1: Provider selection
        s1 = Gtk.Label(label="STEP 1 · Choose Provider", xalign=0)
        s1.add_css_class("step-badge")
        box.append(s1)

        prov_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.prov_buttons = {}
        first_btn = None
        for key, info in PROVIDERS.items():
            btn = Gtk.ToggleButton(label=info["name"])
            if first_btn is None:
                first_btn = btn
                btn.set_active(True)
            else:
                btn.set_group(first_btn)
            btn.connect("toggled", self._on_provider_toggled, key)
            prov_row.append(btn)
            self.prov_buttons[key] = btn
        box.append(prov_row)

        # Step 2: API Key + Model + Test Connection
        s2 = Gtk.Label(label="STEP 2 · Connect API Key", xalign=0)
        s2.add_css_class("step-badge")
        box.append(s2)

        self.provider_hint = Gtk.Label(label=PROVIDERS["gemini"]["hint"], xalign=0)
        self.provider_hint.add_css_class("dim-label")
        box.append(self.provider_hint)

        self.key_entry = Gtk.PasswordEntry()
        self.key_entry.set_show_peek_icon(True)
        self.key_entry.set_property("placeholder-text", "Paste API key…")
        box.append(self.key_entry)

        model_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.model_entry = Gtk.Entry(text=PROVIDERS["gemini"]["model"])
        self.model_entry.set_hexpand(True)
        self.model_entry.set_placeholder_text("Model name")
        model_row.append(self.model_entry)

        self.test_btn = Gtk.Button(label="Test Connection")
        self.test_btn.connect("clicked", self._on_test_connection)
        model_row.append(self.test_btn)
        box.append(model_row)

        self.test_result = Gtk.Label(label="", xalign=0)
        self.test_result.set_wrap(True)
        box.append(self.test_result)

        # Step 3: Trust Defaults
        s3 = Gtk.Label(label="STEP 3 · Trust & Voice Defaults", xalign=0)
        s3.add_css_class("step-badge")
        box.append(s3)

        self.auto_intent_chk = Gtk.CheckButton(
            label="Automatic intent detection (always shows what Enter will do)"
        )
        self.auto_intent_chk.set_active(True)
        box.append(self.auto_intent_chk)

        self.confirm_comms_chk = Gtk.CheckButton(
            label="Always require confirmation before placing calls or sending messages"
        )
        self.confirm_comms_chk.set_active(True)
        box.append(self.confirm_comms_chk)

        self.voice_offload_chk = Gtk.CheckButton(
            label="Voice: local-first with automatic UXP offload to stronger peers"
        )
        self.voice_offload_chk.set_active(True)
        box.append(self.voice_offload_chk)

        # Footer buttons
        footer = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        footer.set_halign(Gtk.Align.END)
        skip_btn = Gtk.Button(label="Skip for now")
        skip_btn.connect("clicked", lambda *_: self.stack.set_visible_child_name("omnibar"))
        footer.append(skip_btn)

        save_btn = Gtk.Button(label="Save & Start Using MinOS")
        save_btn.add_css_class("suggested-action")
        save_btn.connect("clicked", self._on_save_onboarding)
        footer.append(save_btn)
        box.append(footer)

        self.stack.add_named(scroll, "onboarding")

    def show_onboarding(self):
        cfg = load_config()
        if cfg:
            prov = cfg.get("provider", "gemini")
            if prov in self.prov_buttons:
                self.prov_buttons[prov].set_active(True)
            self.key_entry.set_text(cfg.get("api_key", ""))
            self.model_entry.set_text(cfg.get("model", PROVIDERS[prov]["model"]))
        self.stack.set_visible_child_name("onboarding")

    def _on_provider_toggled(self, btn, key):
        if not btn.get_active():
            return
        self.selected_provider = key
        info = PROVIDERS[key]
        self.model_entry.set_text(info["model"])
        self.provider_hint.set_text(info["hint"])
        self.test_result.set_text("")

    def _on_test_connection(self, *_):
        key = self.key_entry.get_text().strip()
        if not key:
            self.test_result.set_text("Please enter an API key first.")
            return
        self.test_result.set_text("Testing connection…")
        self.test_btn.set_sensitive(False)
        prov = self.selected_provider
        model = self.model_entry.get_text().strip() or PROVIDERS[prov]["model"]

        def worker():
            t0 = time.monotonic()
            try:
                if prov == "gemini":
                    url = f"{PROVIDERS[prov]['base_url']}/v1beta/models/{model}:generateContent?key={key}"
                    req = urllib.request.Request(
                        url,
                        data=json.dumps({"contents": [{"parts": [{"text": "ping"}]}]}).encode(),
                        headers={"Content-Type": "application/json"},
                    )
                elif prov == "claude":
                    url = f"{PROVIDERS[prov]['base_url']}/v1/messages"
                    req = urllib.request.Request(
                        url,
                        data=json.dumps(
                            {
                                "model": model,
                                "max_tokens": 16,
                                "messages": [{"role": "user", "content": "ping"}],
                            }
                        ).encode(),
                        headers={
                            "Content-Type": "application/json",
                            "x-api-key": key,
                            "anthropic-version": "2023-06-01",
                        },
                    )
                else:
                    url = f"{PROVIDERS[prov]['base_url']}/chat/completions"
                    req = urllib.request.Request(
                        url,
                        data=json.dumps(
                            {
                                "model": model,
                                "max_tokens": 16,
                                "messages": [{"role": "user", "content": "ping"}],
                            }
                        ).encode(),
                        headers={
                            "Content-Type": "application/json",
                            "Authorization": f"Bearer {key}",
                        },
                    )
                with urllib.request.urlopen(req, timeout=12) as resp:
                    ms = int((time.monotonic() - t0) * 1000)
                    msg = f"✓ Connected ({resp.status}) in {ms} ms"
            except urllib.error.HTTPError as e:
                msg = f"✗ HTTP {e.code}: {e.reason}"
            except Exception as e:
                msg = f"✗ {e}"
            GLib.idle_add(self._finish_test, msg)

        threading.Thread(target=worker, daemon=True).start()

    def _finish_test(self, msg):
        self.test_result.set_text(msg)
        self.test_btn.set_sensitive(True)

    def _on_save_onboarding(self, *_):
        prov = self.selected_provider
        cfg = {
            "provider": prov,
            "api_key": self.key_entry.get_text().strip(),
            "model": self.model_entry.get_text().strip() or PROVIDERS[prov]["model"],
            "base_url": PROVIDERS[prov]["base_url"],
            "intent_mode": "Automatic" if self.auto_intent_chk.get_active() else "ExplicitOnly",
            "always_confirm_comms": self.confirm_comms_chk.get_active(),
            "voice_auto_offload": self.voice_offload_chk.get_active(),
        }
        save_config(cfg)
        self.stack.set_visible_child_name("omnibar")
        self.entry.grab_focus()
        if self.pending_query:
            q = self.pending_query
            self.pending_query = None
            self.entry.set_text(q)
            self._on_submit()

    def _fill_and_focus(self, text):
        self.entry.set_text(text)
        self.entry.grab_focus()

    def _on_query_changed(self, entry):
        hint, chips = classify_hint(entry.get_text())
        self.enter_pill.set_text(hint)
        child = self.chips_box.get_first_child()
        while child:
            nxt = child.get_next_sibling()
            self.chips_box.remove(child)
            child = nxt
        for c in chips:
            lbl = Gtk.Label(label=c)
            lbl.add_css_class("scope-chip")
            self.chips_box.append(lbl)

    def _on_mic_clicked(self, *_):
        self.output_card.set_visible(True)
        self.status_label.set_text(
            "🎙 Voice pipeline ready (local-first STT/TTS over PipeWire with automatic UXP offload)."
        )

    def _on_submit(self, *_):
        query = self.entry.get_text().strip()
        if not query:
            return
        if load_config() is None:
            self.pending_query = query
            self.show_onboarding()
            return

        self.output_card.set_visible(True)
        self.status_label.set_text(f"⚡ Working on: {query}…")

        def worker():
            try:
                res = subprocess.run(
                    ["minos-launcher", "--ask", query],
                    capture_output=True,
                    text=True,
                    timeout=45,
                )
                out = (res.stdout or res.stderr or "Done.").strip()
            except Exception as e:
                out = f"Error: {e}"
            GLib.idle_add(self._show_result, out)

        threading.Thread(target=worker, daemon=True).start()

    def _show_result(self, text):
        self.status_label.set_text(text)

    def _minimize_to_orb(self):
        self.set_visible(False)
        if self.orb is None:
            self.orb = WorkingOrbWindow(self.get_application(), self._expand_from_orb)
        self.orb.present()

    def _expand_from_orb(self):
        if self.orb is not None:
            self.orb.set_visible(False)
        self.present()


class MinosOmnibarApp(Adw.Application):
    def __init__(self):
        super().__init__(application_id="com.minos.Omnibar")

    def do_activate(self):
        provider = Gtk.CssProvider()
        provider.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )
        win = MinosOmnibarWindow(self)
        win.present()


if __name__ == "__main__":
    MinosOmnibarApp().run()
