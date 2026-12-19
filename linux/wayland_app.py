"""Linux GTK host: desktop shortcut, full-screen capture, and OCR overlay."""

import importlib
import io
import os
from pathlib import Path
import subprocess
import threading
import time
from urllib.parse import unquote, urlparse
import uuid

import gi
import cairo

gi.require_foreign("cairo")
gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GdkPixbuf, Gio, GLib, Gtk

from screen_to_search import (APP_ID, SEARCH_URLS, autostart_path, copy_data, load_settings,
                              open_text, open_url, save_settings, set_autostart, wayland_desktop)
from desktop_backends import (ExternalShortcut, X11Shortcut, capture_fullscreen,
                              runtime_paths, send_command)
from v6_ocr import recognize_text, recognize_words
from qr_codes import QrCode, detect_entities, find_qr_codes, parse_code_payload, web_link
from word_selection import (WordIndex, bounds_for_indices, character_at, character_range_words,
                            monitor_crops, move_character, text_for_character_range, text_for_indices)


PORTAL_NAME = "org.freedesktop.portal.Desktop"
PORTAL_PATH = "/org/freedesktop/portal/desktop"


class Portal:
    def __init__(self):
        self.bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        self.registration_error = None
        try:
            self.bus.call_sync(PORTAL_NAME, PORTAL_PATH, "org.freedesktop.host.portal.Registry",
                               "Register", GLib.Variant("(sa{sv})", (APP_ID, {})), None,
                               Gio.DBusCallFlags.NONE, 5000, None)
        except GLib.Error as exc:
            # Older portals may infer the application ID from the desktop launcher.
            self.registration_error = str(exc)

    def proxy(self, interface):
        return Gio.DBusProxy.new_sync(self.bus, Gio.DBusProxyFlags.NONE, None,
                                      PORTAL_NAME, PORTAL_PATH, interface, None)

    def has_interface(self, name):
        try:
            value = self.bus.call_sync(PORTAL_NAME, PORTAL_PATH,
                                       "org.freedesktop.DBus.Introspectable", "Introspect", None,
                                       GLib.VariantType("(s)"), Gio.DBusCallFlags.NONE, 5000,
                                       None).unpack()[0]
            return "org.freedesktop.portal." + name in value
        except GLib.Error:
            return False

    def request(self, interface, method, signature, values, timeout_seconds=120, extra_options=None):
        token = "sts" + uuid.uuid4().hex
        sender = self.bus.get_unique_name().lstrip(":").replace(".", "_")
        path = f"/org/freedesktop/portal/desktop/request/{sender}/{token}"
        result = {}
        loop = GLib.MainLoop()

        def response(_bus, _sender, _path, _interface, _signal, parameters):
            result["value"] = parameters.unpack()
            loop.quit()

        subscription = self.bus.signal_subscribe(PORTAL_NAME, "org.freedesktop.portal.Request",
                                                 "Response", path, None,
                                                 Gio.DBusSignalFlags.NONE, response)
        expired = {"value": False}

        def timeout():
            expired["value"] = True
            loop.quit()
            return False

        try:
            options = {"handle_token": GLib.Variant("s", token)}
            if extra_options:
                options.update(extra_options)
            args = (*values, options)
            self.proxy(interface).call_sync(method, GLib.Variant(signature, args),
                                            Gio.DBusCallFlags.NONE, 10000, None)
            timer = GLib.timeout_add_seconds(timeout_seconds, timeout)
            try:
                loop.run()
            finally:
                if not expired["value"]:
                    GLib.source_remove(timer)
        finally:
            self.bus.signal_unsubscribe(subscription)
        if "value" not in result:
            raise RuntimeError(f"{method} timed out.")
        code, payload = result["value"]
        if code != 0:
            raise RuntimeError(f"{method} was cancelled or denied by the desktop (code {code}).")
        return {key: variant.unpack() if hasattr(variant, "unpack") else variant
                for key, variant in payload.items()}

    def screenshot(self):
        options = {"interactive": GLib.Variant("b", False)}
        version = self.proxy("org.freedesktop.portal.Screenshot").get_cached_property("version")
        if version is not None and version.unpack() >= 3:
            options["target"] = GLib.Variant("u", 1)
        result = self.request("org.freedesktop.portal.Screenshot", "Screenshot",
                              "(sa{sv})", ("",), 120, options)
        uri = result.get("uri", "")
        if not uri.startswith("file:"):
            raise RuntimeError("The screenshot portal returned no local image.")
        return Path(unquote(urlparse(uri).path))


class Shortcut:
    def __init__(self, portal, activated, deactivated):
        self.portal = portal
        self.activated = activated
        self.deactivated = deactivated
        self.session = None
        self.signals = []

    def start(self):
        created = self.portal.request("org.freedesktop.portal.GlobalShortcuts", "CreateSession",
                                      "(a{sv})", (), 60, {
                                          "session_handle_token": GLib.Variant("s", "sts" + uuid.uuid4().hex),
                                      })
        self.session = created["session_handle"]
        shortcut = [("capture", {
            "description": GLib.Variant("s", "Hold to capture with Screen to Search"),
            "preferred_trigger": GLib.Variant("s", "F8"),
        })]
        bound = self.portal.request("org.freedesktop.portal.GlobalShortcuts", "BindShortcuts",
                                    "(oa(sa{sv})sa{sv})", (self.session, shortcut, ""), 120)
        if not bound.get("shortcuts"):
            raise RuntimeError("No global shortcut was assigned by the desktop.")

        def signal(_bus, _sender, _path, _interface, name, parameters):
            session, shortcut_id, _time, _options = parameters.unpack()
            if session == self.session and shortcut_id == "capture":
                (self.activated if name == "Activated" else self.deactivated)()

        for name in ("Activated", "Deactivated"):
            self.signals.append(self.portal.bus.signal_subscribe(
                PORTAL_NAME, "org.freedesktop.portal.GlobalShortcuts", name, PORTAL_PATH,
                None, Gio.DBusSignalFlags.NONE, signal))

    def stop(self):
        for subscription in self.signals:
            self.portal.bus.signal_unsubscribe(subscription)
        self.signals.clear()
        if self.session:
            try:
                self.portal.bus.call_sync(PORTAL_NAME, self.session, "org.freedesktop.portal.Session",
                                          "Close", None, None, Gio.DBusCallFlags.NONE, 5000, None)
            except GLib.Error:
                pass
            self.session = None

    def configure(self):
        if not self.session:
            raise RuntimeError("Enable the shortcut first.")
        self.portal.proxy("org.freedesktop.portal.GlobalShortcuts").call_sync(
            "ConfigureShortcuts", GLib.Variant("(osa{sv})", (self.session, "", {})),
            Gio.DBusCallFlags.NONE, 10000, None)


class CaptureOverlay(Gtk.Window):
    def __init__(self, host, pixbuf, words, monitor_index=None):
        super().__init__(title="Screen to Search capture")
        self.host = host
        self.pixbuf = pixbuf
        self.words = words
        self.word_index = WordIndex(words)
        self.mode = "smart"
        self.selected = set()
        self.character_range = None
        self.selection_text = ""
        self.qr_codes = []
        self.selected_qr = None
        self.hover_qr = None
        self.entities = {"url": None, "email": None, "color": None}
        self.cursor_point = None
        self.rect = None
        self.polygon = None
        self.drawing = []
        self.history = []
        self.focused_word = -1
        self.focused_character = 0
        self.keyboard_anchor = None
        self.start_word = None
        self.start_character = 0
        self.start_point = None
        self.before_drag = None
        self.scale = 1.0
        self.offset_x = 0
        self.offset_y = 0
        self.set_decorated(False)
        self.set_keep_above(True)
        if monitor_index is None:
            self.fullscreen()
        else:
            self.fullscreen_on_monitor(Gdk.Screen.get_default(), monitor_index)
        self.connect("key-press-event", self.on_key)
        self.connect("destroy", lambda *_: self.host.overlay_closed(self))

        styles = Gtk.CssProvider()
        styles.load_from_data(b"""
            .sts-toolbar, .sts-actions, .sts-status {
                background: rgba(18, 24, 36, 0.92);
                border: 1px solid rgba(255, 255, 255, 0.14);
                border-radius: 10px;
                padding: 6px;
            }
            .sts-toolbar button, .sts-actions button {
                background: rgba(44, 60, 94, 0.88);
                color: #eef4fc;
                border: 1px solid rgba(90, 118, 170, 0.65);
                border-radius: 7px;
                padding: 4px 10px;
            }
            .sts-toolbar button.sts-active {
                background: rgba(67, 118, 212, 0.96);
                border-color: rgba(124, 172, 248, 0.95);
                color: #ffffff;
            }
            .sts-badge { color: #82d4ff; font-weight: 600; font-size: 11px; }
            .sts-status { color: #e8f0fc; padding: 8px 14px; }
        """)
        Gtk.StyleContext.add_provider_for_screen(Gdk.Screen.get_default(), styles,
                                                  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        overlay = Gtk.Overlay()
        self.add(overlay)
        self.surface = Gtk.DrawingArea()
        self.surface.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK |
                                Gdk.EventMask.POINTER_MOTION_MASK)
        self.surface.connect("draw", self.draw)
        self.surface.connect("button-press-event", self.on_press)
        self.surface.connect("button-release-event", self.on_release)
        self.surface.connect("motion-notify-event", self.on_motion)
        overlay.add(self.surface)

        toolbar = Gtk.Box(spacing=6)
        toolbar.set_halign(Gtk.Align.START)
        toolbar.set_valign(Gtk.Align.START)
        toolbar.set_margin_start(14)
        toolbar.set_margin_top(14)
        toolbar.get_style_context().add_class("sts-toolbar")
        self.mode_buttons = {}
        for mode_id, label in (("smart", "Smart (A)"), ("text", "Text (T)"),
                               ("rectangle", "Rect (R)"), ("lasso", "Lasso (L)"),
                               ("eyedropper", "Color (E)")):
            button = Gtk.Button(label=label)
            button.connect("clicked", lambda _button, m=mode_id: self.set_mode(m))
            if mode_id == "smart":
                button.get_style_context().add_class("sts-active")
            toolbar.pack_start(button, False, False, 0)
            self.mode_buttons[mode_id] = button
        close_btn = Gtk.Button(label="Close")
        close_btn.connect("clicked", lambda *_: self.destroy())
        toolbar.pack_start(close_btn, False, False, 0)
        overlay.add_overlay(toolbar)
        self.toolbar = toolbar

        self.status = Gtk.Label(label="Reading screen text…")
        self.status.set_halign(Gtk.Align.CENTER)
        self.status.set_valign(Gtk.Align.START)
        self.status.set_margin_top(70)
        self.status.get_style_context().add_class("sts-status")
        overlay.add_overlay(self.status)
        overlay.set_overlay_pass_through(self.status, True)

        actions = Gtk.Box(spacing=6)
        actions.set_halign(Gtk.Align.CENTER)
        actions.set_valign(Gtk.Align.END)
        actions.set_margin_bottom(18)
        actions.get_style_context().add_class("sts-actions")
        self.action_buttons = {}
        for label, kind in (("Open link", "open_entity_url"), ("Email", "send_entity_email"),
                            ("#HEX", "copy_entity_color"), ("Copy text", "copy_text"),
                            ("Copy image", "copy_image"), ("Save PNG", "save_image"),
                            ("Search", "search"), ("Translate", "translate")):
            button = Gtk.Button(label=label)
            button.connect("clicked", lambda _button, action=kind: self.execute(action))
            actions.pack_start(button, False, False, 0)
            self.action_buttons[kind] = button
        overlay.add_overlay(actions)
        self.actions = actions

        self.qr_actions = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self.qr_actions.set_halign(Gtk.Align.CENTER)
        self.qr_actions.set_valign(Gtk.Align.END)
        self.qr_actions.set_margin_bottom(18)
        self.qr_actions.get_style_context().add_class("sts-actions")
        self.qr_badge = Gtk.Label(label="QR Code")
        self.qr_badge.set_halign(Gtk.Align.START)
        self.qr_badge.get_style_context().add_class("sts-badge")
        self.qr_actions.pack_start(self.qr_badge, False, False, 0)
        scroll = Gtk.ScrolledWindow()
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        scroll.set_size_request(390, 56)
        self.qr_preview = Gtk.TextView(editable=False, wrap_mode=Gtk.WrapMode.CHAR, accepts_tab=False)
        self.qr_preview.get_accessible().set_name("QR code contents")
        scroll.add(self.qr_preview)
        self.qr_actions.pack_start(scroll, True, True, 0)
        buttons = Gtk.Box(spacing=6)
        self.open_qr_button = Gtk.Button(label="Open link")
        self.open_qr_button.connect("clicked", lambda *_: self.execute("open_link"))
        self.wifi_pass_button = Gtk.Button(label="Copy password")
        self.wifi_pass_button.connect("clicked", lambda *_: self.execute("copy_wifi_password"))
        self.wifi_ssid_button = Gtk.Button(label="Copy SSID")
        self.wifi_ssid_button.connect("clicked", lambda *_: self.execute("copy_wifi_ssid"))
        self.copy_qr_button = Gtk.Button(label="Copy contents")
        self.copy_qr_button.connect("clicked", lambda *_: self.execute("copy_qr"))
        for b in (self.open_qr_button, self.wifi_pass_button, self.wifi_ssid_button, self.copy_qr_button):
            buttons.pack_start(b, False, False, 0)
        self.qr_actions.pack_start(buttons, False, False, 0)
        overlay.add_overlay(self.qr_actions)
        self.show_all()
        for panel in (self.actions, self.qr_actions):
            panel.set_no_show_all(True)
            panel.hide()
        self.present()

    def transform(self):
        width = self.surface.get_allocated_width()
        height = self.surface.get_allocated_height()
        self.scale = min(width / self.pixbuf.get_width(), height / self.pixbuf.get_height())
        self.offset_x = (width - self.pixbuf.get_width() * self.scale) / 2
        self.offset_y = (height - self.pixbuf.get_height() * self.scale) / 2

    def image_point(self, x, y):
        self.transform()
        return (max(0, min(self.pixbuf.get_width(), (x - self.offset_x) / self.scale)),
                max(0, min(self.pixbuf.get_height(), (y - self.offset_y) / self.scale)))

    def draw(self, _surface, cr):
        self.transform()
        cr.set_source_rgb(0.08, 0.10, 0.14)
        cr.paint()
        cr.translate(self.offset_x, self.offset_y)
        cr.scale(self.scale, self.scale)
        Gdk.cairo_set_source_pixbuf(cr, self.pixbuf, 0, 0)
        cr.paint()
        cr.set_source_rgba(0, 0, 0, 0.38)
        cr.paint()
        bounds = self.selected_bounds() if self.selected_qr else self.rect or self.selected_bounds()
        if bounds:
            cr.save()
            if self.polygon and len(self.polygon) >= 3:
                cr.move_to(*self.polygon[0])
                for point in self.polygon[1:]:
                    cr.line_to(*point)
                cr.close_path()
            else:
                x0, y0, x1, y1 = bounds
                cr.rectangle(x0, y0, x1 - x0, y1 - y0)
            cr.clip()
            Gdk.cairo_set_source_pixbuf(cr, self.pixbuf, 0, 0)
            cr.paint()
            cr.restore()
        cr.set_line_width(2 / self.scale)
        if self.character_range:
            first, last = self.character_range
            selected = character_range_words(self.words, first, last)
        else:
            selected = [self.words[index] for index in sorted(self.selected)]
        for word in selected:
            cr.set_source_rgba(0.15, 0.55, 1.0, 0.38)
            cr.rectangle(word.x, word.y, word.width, word.height)
            cr.fill_preserve()
            cr.set_source_rgba(0.1, 0.4, 1.0, 0.9)
            cr.stroke()
        if self.focused_word >= 0 and self.focused_word not in self.selected:
            word = self.words[self.focused_word]
            if self.mode == "text" and word.characters:
                word = word.characters[self.focused_character]
            cr.set_source_rgba(0.1, 0.4, 1.0, 0.9)
            cr.rectangle(word.x, word.y, word.width, word.height)
            cr.stroke()
        if self.rect and not self.selected_qr:
            x0, y0, x1, y1 = self.rect
            cr.set_source_rgba(0.15, 0.55, 1.0, 0.23)
            cr.rectangle(x0, y0, x1 - x0, y1 - y0)
            cr.fill_preserve()
            cr.set_source_rgb(0.15, 0.55, 1.0)
            cr.stroke()
        if self.polygon and len(self.polygon) >= 2:
            cr.move_to(*self.polygon[0])
            for point in self.polygon[1:]:
                cr.line_to(*point)
            cr.set_source_rgb(1, 1, 1)
            cr.stroke()
        if self.mode == "smart":
            for code in self.qr_codes:
                x0, y0, x1, y1 = code.bounds
                cr.rectangle(x0, y0, x1 - x0, y1 - y0)
                Gdk.cairo_set_source_pixbuf(cr, self.pixbuf, 0, 0)
                cr.fill_preserve()
                cr.set_source_rgb(0.08, 0.10, 0.16)
                cr.set_line_width(5 / self.scale)
                cr.stroke_preserve()
                border = (1, 1, 1) if code in (self.selected_qr, self.hover_qr) else (0.41, 0.85, 1.0)
                cr.set_source_rgb(*border)
                cr.set_line_width(2 / self.scale)
                cr.stroke()
        if self.mode == "eyedropper" and getattr(self, "cursor_point", None) is not None:
            cx, cy = self.cursor_point
            rgb = self.sample_pixel(cx, cy)
            if rgb is not None:
                r, g, b = rgb
                inv = 1.0 / self.scale
                bw, bh = 152 * inv, 48 * inv
                lx = cx + 18 * inv
                ly = cy + 18 * inv
                if lx + bw > self.pixbuf.get_width():
                    lx = max(4, cx - bw - 18 * inv)
                if ly + bh > self.pixbuf.get_height():
                    ly = max(4, cy - bh - 18 * inv)
                cr.set_source_rgba(0.07, 0.10, 0.15, 0.92)
                cr.rectangle(lx, ly, bw, bh)
                cr.fill_preserve()
                cr.set_source_rgba(1, 1, 1, 0.25)
                cr.set_line_width(1 * inv)
                cr.stroke()
                sw = 24 * inv
                cr.set_source_rgb(r / 255.0, g / 255.0, b / 255.0)
                cr.rectangle(lx + 10 * inv, ly + 12 * inv, sw, sw)
                cr.fill_preserve()
                cr.set_source_rgb(1, 1, 1)
                cr.stroke()
                cr.set_source_rgb(0.95, 0.97, 1.0)
                cr.set_font_size(12 * inv)
                cr.move_to(lx + 42 * inv, ly + 22 * inv)
                cr.show_text(f"#{r:02X}{g:02X}{b:02X}")
                cr.set_source_rgb(0.70, 0.78, 0.88)
                cr.set_font_size(10 * inv)
                cr.move_to(lx + 42 * inv, ly + 38 * inv)
                cr.show_text(f"rgb({r}, {g}, {b})")
        return False

    def sample_pixel(self, x, y):
        w, h = self.pixbuf.get_width(), self.pixbuf.get_height()
        px = max(0, min(w - 1, int(x)))
        py = max(0, min(h - 1, int(y)))
        n_ch = self.pixbuf.get_n_channels()
        stride = self.pixbuf.get_rowstride()
        pixels = self.pixbuf.get_pixels()
        off = py * stride + px * n_ch
        if off + 2 < len(pixels):
            return pixels[off], pixels[off + 1], pixels[off + 2]
        return None

    def word_at(self, x, y, extend=False):
        return self.word_index.word_at(x, y, extend)

    def selected_bounds(self):
        if self.character_range:
            selected = character_range_words(self.words, *self.character_range)
            return bounds_for_indices(selected, range(len(selected)))
        return bounds_for_indices(self.words, self.selected)

    def on_press(self, _surface, event):
        if event.button == 3:
            if self.rect or self.selected or self.selected_qr:
                self.clear()
            else:
                self.destroy()
            return True
        if event.button != 1:
            return False
        x, y = self.image_point(event.x, event.y)
        if self.mode == "eyedropper":
            rgb = self.sample_pixel(x, y)
            if rgb is not None:
                r, g, b = rgb
                shift = bool(getattr(event, "state", 0) & Gdk.ModifierType.SHIFT_MASK)
                val = f"rgb({r}, {g}, {b})" if shift else f"#{r:02X}{g:02X}{b:02X}"
                copy_data(val.encode("utf-8"), "text/plain;charset=utf-8")
                self.destroy()
            return True
        self.before_drag = self.snapshot()
        self.start_word = self.word_at(x, y) if self.mode in ("smart", "text") else None
        self.start_character = character_at(self.words[self.start_word], x, y) if self.start_word is not None else 0
        self.keyboard_anchor = None
        self.start_point = (x, y)
        self.selected.clear()
        self.character_range = None
        self.selection_text = ""
        self.selected_qr = None
        self.rect = None
        self.polygon = [(x, y)] if self.mode == "lasso" else None
        self.actions.hide()
        self.qr_actions.hide()
        if self.start_word is not None:
            self.selected.add(self.start_word)
            self.focused_word, self.focused_character = self.start_word, self.start_character
            if self.mode == "text":
                position = (self.start_word, self.start_character)
                self.character_range = (position, position)
        self.surface.queue_draw()
        return True

    def on_motion(self, _surface, event):
        if self.start_point is None or not (event.state & Gdk.ModifierType.BUTTON1_MASK):
            if self.mode == "eyedropper":
                self.cursor_point = self.image_point(event.x, event.y)
                self.surface.queue_draw()
                return True
            if self.qr_codes:
                code = self.qr_at(*self.image_point(event.x, event.y))
                if code != self.hover_qr:
                    self.hover_qr = code
                    window = self.surface.get_window()
                    if window is not None:
                        cursor = Gdk.Cursor.new_from_name(window.get_display(), "pointer") if code else None
                        window.set_cursor(cursor)
                    self.surface.queue_draw()
            return False
        x, y = self.image_point(event.x, event.y)
        if self.mode == "lasso":
            self.polygon.append((x, y))
        elif self.start_word is not None:
            end = self.word_at(x, y, extend=True)
            if end is not None:
                self.selected = set(range(min(self.start_word, end), max(self.start_word, end) + 1))
                if self.mode == "text":
                    self.character_range = ((self.start_word, self.start_character),
                                            (end, character_at(self.words[end], x, y)))
        else:
            x0, y0 = self.start_point
            self.rect = (min(x0, x), min(y0, y), max(x0, x), max(y0, y))
            if self.mode in ("smart", "text"):
                self.selected = {i for i, word in enumerate(self.words) if word.intersects(self.rect)}
        self.surface.queue_draw()
        return True

    def on_release(self, _surface, event):
        if event.button != 1 or self.start_point is None:
            return False
        x, y = self.image_point(event.x, event.y)
        start_x, start_y = self.start_point
        moved = (x - start_x) ** 2 + (y - start_y) ** 2 >= (16 if self.mode == "text" else 64)
        code = self.qr_at(start_x, start_y) if not moved else None
        if code:
            self.select_qr(code)
        elif self.mode == "lasso":
            self.polygon.append((x, y))
            if len(self.polygon) >= 3:
                xs, ys = zip(*self.polygon)
                self.rect = (min(xs), min(ys), max(xs), max(ys))
                if self.rect[2] - self.rect[0] >= 8 and self.rect[3] - self.rect[1] >= 8:
                    self.selected = {i for i, word in enumerate(self.words) if word.intersects(self.rect)}
                    self.selection_text = self.recognize_crop()
                    self.commit("Lasso selected. Choose an action.")
        elif self.mode == "rectangle":
            self.rect = (min(start_x, x), min(start_y, y), max(start_x, x), max(start_y, y))
            if self.rect[2] - self.rect[0] >= 8 and self.rect[3] - self.rect[1] >= 8:
                self.selection_text = self.recognize_crop()
                self.commit("Rectangle selected. Choose an action.")
        elif self.start_word is not None:
            end = self.word_at(x, y, extend=True)
            if not moved:
                self.selected = {self.start_word}
                if self.mode == "text":
                    position = (self.start_word, self.start_character)
                    self.character_range = (position, position)
                    self.keyboard_anchor = position
            elif end is not None:
                self.selected = set(range(min(self.start_word, end), max(self.start_word, end) + 1))
                self.focused_word = end
                self.focused_character = character_at(self.words[end], x, y)
                if self.mode == "text":
                    self.keyboard_anchor = (self.start_word, self.start_character)
                    self.character_range = (self.keyboard_anchor, (end, self.focused_character))
            else:
                self.character_range = None
                self.rect = (min(start_x, x), min(start_y, y), max(start_x, x), max(start_y, y))
                self.selected = {i for i, word in enumerate(self.words) if word.intersects(self.rect)}
            if self.selected:
                self.selection_text = (text_for_character_range(self.words, *self.character_range)
                                       if self.character_range else text_for_indices(self.words, self.selected))
                self.commit("Text selected. Choose an action.")
            elif self.mode == "smart" and self.rect:
                self.selection_text = self.recognize_crop()
                self.commit("Area selected. Choose an action.")
        else:
            self.rect = (min(start_x, x), min(start_y, y), max(start_x, x), max(start_y, y))
            if not moved:
                self.rect = (max(0, x - 120), max(0, y - 55),
                             min(self.pixbuf.get_width(), x + 120),
                             min(self.pixbuf.get_height(), y + 55))
                found = self.recognize_point(x, y)
                if found:
                    self.selection_text, self.rect = found
                    self.commit("Small text selected. Choose an action.")
                else:
                    self.status.set_text("No text at that point. Drag around it to select the image.")
                    self.rect = None
            elif self.mode == "smart":
                self.selected = {i for i, word in enumerate(self.words) if word.intersects(self.rect)}
                self.selection_text = text_for_indices(self.words, self.selected) or self.recognize_crop()
                self.commit("Area selected. Choose an action.")
            elif self.mode == "text":
                self.status.set_text("No text found at the drag start. Try Smart or Rectangle.")
                self.rect = None
        self.start_word = None
        self.start_point = None
        self.surface.queue_draw()
        return True

    def on_key(self, _window, event):
        if event.keyval == Gdk.KEY_Escape:
            self.destroy()
            return True
        focus = self.get_focus()
        if focus is self.qr_preview:
            return False
        if focus in (self.open_qr_button, self.copy_qr_button) and event.keyval in (Gdk.KEY_Return, Gdk.KEY_space):
            return False
        if event.state & Gdk.ModifierType.CONTROL_MASK and event.keyval in (Gdk.KEY_z, Gdk.KEY_Z):
            self.undo()
            return True
        key_c = (getattr(Gdk, "KEY_c", None), getattr(Gdk, "KEY_C", None))
        key_s = (getattr(Gdk, "KEY_s", None), getattr(Gdk, "KEY_S", None))
        if event.state & Gdk.ModifierType.CONTROL_MASK and event.keyval in key_c:
            if self.selected_qr is not None:
                self.execute("copy_qr")
            elif self.selection_text.strip():
                self.execute("copy_text")
            elif self.rect or self.selected:
                self.execute("copy_image")
            return True
        if event.state & Gdk.ModifierType.CONTROL_MASK and event.keyval in key_s:
            if self.rect or self.selected:
                self.execute("save_image")
            return True
        if event.keyval in (Gdk.KEY_Delete, Gdk.KEY_BackSpace):
            self.clear()
            return True
        modes = {Gdk.KEY_a: "smart", Gdk.KEY_t: "text", Gdk.KEY_r: "rectangle", Gdk.KEY_l: "lasso"}
        key_e = getattr(Gdk, "KEY_e", None)
        if key_e is not None:
            modes[key_e] = "eyedropper"
        if event.keyval in modes:
            self.set_mode(modes[event.keyval])
            return True
        if (event.keyval == Gdk.KEY_q and self.mode == "smart" and self.qr_codes
                and not event.state & Gdk.ModifierType.CONTROL_MASK):
            index = self.qr_codes.index(self.selected_qr) if self.selected_qr in self.qr_codes else -1
            self.before_drag = self.snapshot()
            self.select_qr(self.qr_codes[(index + 1) % len(self.qr_codes)])
            self.copy_qr_button.grab_focus()
            return True
        if self.mode in ("smart", "text") and self.words:
            if event.keyval in (Gdk.KEY_Left, Gdk.KEY_Up, Gdk.KEY_Right, Gdk.KEY_Down):
                step = -1 if event.keyval in (Gdk.KEY_Left, Gdk.KEY_Up) else 1
                old = (self.focused_word, self.focused_character) if self.focused_word >= 0 else (0, 0)
                if self.focused_word < 0:
                    current = old
                elif self.mode == "text" and event.keyval in (Gdk.KEY_Left, Gdk.KEY_Right):
                    current = move_character(self.words, old, step)
                else:
                    index = max(0, min(len(self.words) - 1, self.focused_word + step))
                    current = (index, min(self.focused_character, max(1, len(self.words[index].characters)) - 1))
                self.focused_word, self.focused_character = current
                if event.state & Gdk.ModifierType.SHIFT_MASK and self.mode == "text":
                    self.before_drag = self.snapshot()
                    if self.keyboard_anchor is None:
                        self.keyboard_anchor = old
                    self.character_range = (self.keyboard_anchor, current)
                    first, last = sorted((self.keyboard_anchor[0], current[0]))
                    self.selected = set(range(first, last + 1))
                    self.rect = None
                    self.selection_text = text_for_character_range(self.words, *self.character_range)
                    self.commit("Text selected. Choose an action.")
                elif event.state & Gdk.ModifierType.SHIFT_MASK and self.selected:
                    anchor = min(self.selected)
                    self.before_drag = self.snapshot()
                    self.selected = set(range(min(anchor, self.focused_word), max(anchor, self.focused_word) + 1))
                    self.character_range = None
                    self.selection_text = text_for_indices(self.words, self.selected)
                    self.commit("Text selected. Choose an action.")
                else:
                    self.keyboard_anchor = None
                word = self.words[self.focused_word]
                text = (word.characters[self.focused_character].text
                        if self.mode == "text" and word.characters else word.text)
                self.status.set_text(f"{'Character' if self.mode == 'text' else 'Word'}: {text}. Press Enter to select.")
                self.surface.queue_draw()
                return True
            if event.keyval in (Gdk.KEY_Return, Gdk.KEY_space) and self.focused_word >= 0:
                self.before_drag = self.snapshot()
                self.selected = {self.focused_word}
                if self.mode == "text":
                    position = (self.focused_word, self.focused_character)
                    self.keyboard_anchor = position
                    self.character_range = (position, position)
                    self.selection_text = text_for_character_range(self.words, position, position)
                else:
                    self.character_range = None
                    self.selection_text = self.words[self.focused_word].text
                self.rect = None
                self.commit("Text selected. Choose an action.")
                return True
        return False

    def snapshot(self):
        return (self.selected.copy(), self.rect, list(self.polygon) if self.polygon else None,
                self.selection_text, self.character_range, self.selected_qr)

    def qr_at(self, x, y):
        if self.mode == "smart":
            return next((code for code in self.qr_codes
                         if code.bounds[0] <= x <= code.bounds[2] and code.bounds[1] <= y <= code.bounds[3]), None)
        return None

    def select_qr(self, code):
        self.selected.clear()
        self.rect = code.bounds
        self.polygon = self.character_range = self.keyboard_anchor = None
        self.selection_text = code.text
        self.commit("QR code selected. Review its contents or choose an action.", qr=code)

    def commit(self, message, qr=None):
        bounds = self.rect or self.selected_bounds()
        if not bounds or (not qr and not self.selected and (bounds[2] - bounds[0] < 8 or bounds[3] - bounds[1] < 8)):
            self.status.set_text("Draw a larger selection.")
            return
        self.history.append(self.before_drag)
        self.history = self.history[-10:]
        self.selected_qr = qr
        self.update_actions()
        self.status.set_text(message)
        self.surface.queue_draw()

    def set_words(self, words):
        if not self.get_visible():
            return False
        self.words = words
        self.word_index = WordIndex(words)
        if not (self.rect or self.selected):
            self.status.set_text("Click a highlighted QR code or press Q."
                                 if self.mode == "smart" and self.qr_codes else
                                 f"{len(words)} words ready. Tap or sweep text; drag empty space for an image.")
        self.surface.queue_draw()
        return False

    def set_qr_codes(self, codes):
        if self.get_visible():
            self.qr_codes = codes
            if self.mode == "smart" and codes and not (self.rect or self.selected):
                self.status.set_text("Click a highlighted QR code or press Q.")
            self.position_toolbar()
            self.surface.queue_draw()
        return False

    def position_toolbar(self):
        self.transform()
        width = self.toolbar.get_allocated_width()
        height = self.toolbar.get_allocated_height()
        right = self.surface.get_allocated_width() - width - 14
        bottom = self.surface.get_allocated_height() - height - 14
        boxes = [(self.offset_x + x0 * self.scale, self.offset_y + y0 * self.scale,
                  self.offset_x + x1 * self.scale, self.offset_y + y1 * self.scale)
                 for x0, y0, x1, y1 in (code.bounds for code in self.qr_codes)]
        alignments = ((Gtk.Align.START, Gtk.Align.START, 14, 14), (Gtk.Align.END, Gtk.Align.START, right, 14),
                      (Gtk.Align.START, Gtk.Align.END, 14, bottom), (Gtk.Align.END, Gtk.Align.END, right, bottom))
        horizontal, vertical, _, _ = next((item for item in alignments if self.mode != "smart" or not any(
            item[2] < x1 and item[2] + width > x0 and item[3] < y1 and item[3] + height > y0
            for x0, y0, x1, y1 in boxes)), alignments[0])
        self.toolbar.set_halign(horizontal)
        self.toolbar.set_valign(vertical)
        self.toolbar.set_margin_start(14 if horizontal == Gtk.Align.START else 0)
        self.toolbar.set_margin_end(14 if horizontal == Gtk.Align.END else 0)
        self.toolbar.set_margin_top(14 if vertical == Gtk.Align.START else 0)
        self.toolbar.set_margin_bottom(14 if vertical == Gtk.Align.END else 0)

    def update_actions(self):
        self.entities = detect_entities(self.selection_text) if self.selected_qr is None else {"url": None, "email": None, "color": None}
        for kind, button in self.action_buttons.items():
            if kind == "open_entity_url":
                button.set_visible(self.entities["url"] is not None)
                button.set_sensitive(self.entities["url"] is not None)
            elif kind == "send_entity_email":
                button.set_visible(self.entities["email"] is not None)
                button.set_sensitive(self.entities["email"] is not None)
            elif kind == "copy_entity_color":
                col = self.entities["color"]
                button.set_visible(col is not None)
                button.set_sensitive(col is not None)
                if col is not None:
                    button.set_label(col[3])
            else:
                button.set_sensitive(kind in ("copy_image", "save_image") or bool(self.selection_text.strip()))
        qr = self.selected_qr
        self.actions.set_visible(qr is None and bool(self.rect or self.selected))
        self.qr_actions.set_visible(qr is not None)
        if qr:
            payload = parse_code_payload(qr.text, getattr(qr, "format", "QR Code"))
            if hasattr(self, "qr_badge"):
                self.qr_badge.set_text(payload["badge"])
            self.qr_preview.get_buffer().set_text(payload["preview"])
            has_open = payload.get("open_url") is not None
            self.open_qr_button.set_visible(has_open)
            if has_open and payload.get("open_label"):
                self.open_qr_button.set_label(payload["open_label"])
            if hasattr(self, "wifi_pass_button"):
                self.wifi_pass_button.set_visible(payload["kind"] == "wifi" and bool(payload.get("password")))
            if hasattr(self, "wifi_ssid_button"):
                self.wifi_ssid_button.set_visible(payload["kind"] == "wifi")

    def set_mode(self, mode):
        self.mode = mode
        self.focused_word = -1
        self.focused_character = 0
        self.keyboard_anchor = None
        self.hover_qr = None
        for mid, btn in getattr(self, "mode_buttons", {}).items():
            ctx = btn.get_style_context()
            if mid == mode:
                ctx.add_class("sts-active")
            else:
                ctx.remove_class("sts-active")
        window = self.surface.get_window()
        if window is not None:
            window.set_cursor(None)
        self.position_toolbar()
        self.status.set_text({"smart": "Click a highlighted QR/barcode or press Q." if self.qr_codes
                              else "Smart: tap/sweep words or drag an area.",
                              "text": "Text: tap a character or drag across text.",
                              "rectangle": "Rectangle: drag around text or an image.",
                              "lasso": "Lasso: draw around text or an image.",
                              "eyedropper": "Color picker: click to copy #HEX (Shift+click for rgb)."}[mode])
        self.surface.queue_draw()

    def undo(self):
        if not self.history:
            return
        (self.selected, self.rect, self.polygon, self.selection_text,
         self.character_range, self.selected_qr) = self.history.pop()
        self.keyboard_anchor = None
        self.update_actions()
        self.status.set_text("Previous selection restored." if self.rect or self.selected else "Selection undone.")
        self.surface.queue_draw()

    def clear(self):
        if self.rect is None and not self.selected:
            return
        self.history.append(self.snapshot())
        self.history = self.history[-10:]
        self.selected.clear()
        self.character_range = None
        self.keyboard_anchor = None
        self.rect = None
        self.polygon = None
        self.selection_text = ""
        self.selected_qr = None
        self.actions.hide()
        self.qr_actions.hide()
        self.status.set_text("Selection cleared. Draw or tap again.")
        self.surface.queue_draw()

    def crop_png(self, white_outside=False):
        x, y, width, height = self.image_bounds()
        if self.polygon and len(self.polygon) >= 3:
            surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, width, height)
            cr = cairo.Context(surface)
            cr.set_source_rgb(1, 1, 1) if white_outside else cr.set_source_rgba(0, 0, 0, 0)
            cr.paint()
            cr.move_to(self.polygon[0][0] - x, self.polygon[0][1] - y)
            for point in self.polygon[1:]:
                cr.line_to(point[0] - x, point[1] - y)
            cr.close_path()
            cr.clip()
            Gdk.cairo_set_source_pixbuf(cr, self.pixbuf, -x, -y)
            cr.paint()
            output = io.BytesIO()
            surface.write_to_png(output)
            return output.getvalue()
        crop = self.pixbuf.new_subpixbuf(x, y, width, height)
        success, data = crop.save_to_bufferv("png", [], [])
        if not success:
            raise RuntimeError("Could not encode the selected image.")
        return bytes(data)

    def recognize_crop(self):
        try:
            return recognize_text(self.crop_png(white_outside=True)).strip()
        except (RuntimeError, ValueError, OSError):
            return ""

    def recognize_point(self, x, y):
        try:
            x0, y0, _, _ = self.image_bounds()
            words = recognize_words(self.crop_png())
            if not words:
                return None
            local_x, local_y = x - x0, y - y0
            hit = next((word for word in words if word.contains(local_x, local_y)), None)
            if hit is None:
                hit = min(words, key=lambda word: (word.x + word.width / 2 - local_x) ** 2
                          + (word.y + word.height / 2 - local_y) ** 2)
                if not (hit.x - 12 <= local_x <= hit.x + hit.width + 12 and
                        hit.y - 12 <= local_y <= hit.y + hit.height + 12):
                    return None
            return hit.text, (x0 + hit.x, y0 + hit.y,
                              x0 + hit.x + hit.width, y0 + hit.y + hit.height)
        except (RuntimeError, ValueError, OSError):
            return None

    def image_bounds(self):
        bounds = self.rect or self.selected_bounds()
        if bounds is None:
            raise ValueError("Select a word or draw a region first.")
        x0, y0, x1, y1 = bounds
        x0 = max(0, min(self.pixbuf.get_width() - 1, int(x0)))
        y0 = max(0, min(self.pixbuf.get_height() - 1, int(y0)))
        x1 = max(x0 + 1, min(self.pixbuf.get_width(), int(x1)))
        y1 = max(y0 + 1, min(self.pixbuf.get_height(), int(y1)))
        return x0, y0, x1 - x0, y1 - y0

    def execute(self, kind):
        try:
            if kind == "open_link":
                payload = parse_code_payload(self.selected_qr.text, getattr(self.selected_qr, "format", "QR Code")) if self.selected_qr else None
                url = payload.get("open_url") if payload else None
                if url is None:
                    raise ValueError("No link found in this code.")
                open_url(url)
            elif kind == "copy_wifi_password":
                payload = parse_code_payload(self.selected_qr.text) if self.selected_qr else {}
                pw = payload.get("password", "")
                if not pw:
                    raise ValueError("No Wi-Fi password found.")
                copy_data(pw.encode("utf-8"), "text/plain;charset=utf-8")
            elif kind == "copy_wifi_ssid":
                payload = parse_code_payload(self.selected_qr.text) if self.selected_qr else {}
                ssid = payload.get("ssid", "")
                if not ssid:
                    raise ValueError("No Wi-Fi SSID found.")
                copy_data(ssid.encode("utf-8"), "text/plain;charset=utf-8")
            elif kind == "copy_qr":
                if self.selected_qr is None:
                    raise ValueError("Select a QR code first.")
                copy_data(self.selected_qr.text.encode("utf-8"), "text/plain;charset=utf-8")
            elif kind == "open_entity_url":
                url = getattr(self, "entities", {}).get("url")
                if url:
                    open_url(url)
            elif kind == "send_entity_email":
                email = getattr(self, "entities", {}).get("email")
                if email:
                    open_url("mailto:" + email)
            elif kind == "copy_entity_color":
                col = getattr(self, "entities", {}).get("color")
                if col:
                    copy_data(col[3].encode("utf-8"), "text/plain;charset=utf-8")
            elif kind == "copy_image":
                copy_data(self.crop_png(), "image/png")
            elif kind == "save_image":
                png = self.crop_png()
                self.destroy()
                dialog = Gtk.FileChooserDialog(
                    title="Save Capture as PNG", action=Gtk.FileChooserAction.SAVE,
                    buttons=(Gtk.STOCK_CANCEL, Gtk.ResponseType.CANCEL, Gtk.STOCK_SAVE, Gtk.ResponseType.OK),
                )
                dialog.set_current_name(f"ScreenToSearch-{int(time.time())}.png")
                if dialog.run() == Gtk.ResponseType.OK and dialog.get_filename():
                    Path(dialog.get_filename()).write_bytes(png)
                dialog.destroy()
                return
            else:
                value = self.selection_text
                if not value:
                    raise ValueError("No words were selected.")
                if kind == "copy_text":
                    copy_data(value.encode("utf-8"), "text/plain;charset=utf-8")
                else:
                    open_text(kind, value, self.host.settings)
            self.destroy()
        except (RuntimeError, ValueError, OSError) as exc:
            self.host.error(str(exc))


class WaylandHost:
    LANGUAGES = (("English", "en"), ("Spanish", "es"), ("French", "fr"),
                 ("German", "de"), ("Portuguese", "pt"), ("Italian", "it"),
                 ("Japanese", "ja"), ("Korean", "ko"), ("Chinese (Simplified)", "zh-CN"),
                 ("Arabic", "ar"), ("Hindi", "hi"), ("Russian", "ru"))

    def __init__(self, capture_now=False):
        self.settings = load_settings()
        self.settings["launch_at_sign_in"] = autostart_path().exists()
        self.settings.setdefault("hold_milliseconds", 350)
        self.settings.setdefault("x11_shortcut", "F8")
        try:
            self.portal = Portal()
        except GLib.Error:
            self.portal = None
        self.overlays = []
        self.restore_settings_after_overlay = False
        self.hold_timer = None
        self.shortcut = None
        self.indicator = None
        self._updating_startup = False
        self._updating_shortcut = False
        self.window = Gtk.Window(title="Screen to Search settings")
        self.window.set_default_size(520, 410)
        self.window.connect("delete-event", self.on_window_close)
        self._settings_built = False
        self.make_indicator()
        if self.indicator is None:
            self.show_settings()
        if self.settings["shortcut_enabled"]:
            self.start_shortcut()
        if capture_now:
            GLib.idle_add(self.capture)

    def make_settings_window(self):
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        box.set_border_width(16)
        self.window.add(box)
        desktop = wayland_desktop() or os.environ.get("XDG_CURRENT_DESKTOP") or "desktop"
        box.pack_start(Gtk.Label(label=f"Hold the {desktop} shortcut to capture, or click Capture."),
                       False, False, 0)
        capture = Gtk.Button(label="Capture now")
        capture.connect("clicked", lambda *_: self.capture())
        box.pack_start(capture, False, False, 0)
        grid = Gtk.Grid(column_spacing=10, row_spacing=8)
        box.pack_start(grid, False, False, 8)

        def field(row, title, widget):
            label = Gtk.Label(label=title)
            label.set_halign(Gtk.Align.START)
            grid.attach(label, 0, row, 1, 1)
            grid.attach(widget, 1, row, 1, 1)

        self.hold = Gtk.SpinButton.new_with_range(0, 1000, 50)
        self.hold.set_value(self.settings["hold_milliseconds"])
        field(0, "Hold duration (0 = Instant)", self.hold)
        field(1, "Text recognition", Gtk.Label(label="Automatic multilingual (PP-OCRv6)"))
        self.engine = Gtk.ComboBoxText()
        for name in SEARCH_URLS:
            self.engine.append_text(name)
        self.engine.set_active(list(SEARCH_URLS).index(self.settings["search_engine"]))
        field(2, "Search engine", self.engine)
        self.target = Gtk.ComboBoxText()
        for name, code in self.LANGUAGES:
            self.target.append(code, name)
        self.target.set_active_id(self.settings["translation_language"])
        field(3, "Translate to", self.target)
        self.shortcut_toggle = Gtk.CheckButton(label="Enable global shortcut")
        self.shortcut_toggle.set_active(self.settings["shortcut_enabled"])
        self.shortcut_toggle.connect("toggled", self.toggle_shortcut)
        grid.attach(self.shortcut_toggle, 0, 4, 2, 1)
        configure = Gtk.Button(label="Change shortcut…")
        configure.connect("clicked", self.configure_shortcut)
        grid.attach(configure, 1, 5, 1, 1)
        self._recording_x11 = False
        if not os.environ.get("WAYLAND_DISPLAY"):
            self.x11_record_btn = Gtk.Button(label=f"Shortcut: {self.settings['x11_shortcut']} (click to change)")
            self.x11_record_btn.connect("clicked", self.start_x11_record)
            grid.attach(self.x11_record_btn, 1, 5, 1, 1)
            self.window.connect("key-press-event", self.on_settings_key_press)
            configure.set_no_show_all(True)
            configure.hide()
        self.startup_toggle = Gtk.CheckButton(label="Start when I sign in")
        self.startup_toggle.set_active(self.settings["launch_at_sign_in"])
        self.startup_toggle.connect("toggled", self.toggle_autostart)
        grid.attach(self.startup_toggle, 0, 6, 2, 1)
        self.quick_copy_toggle = Gtk.CheckButton(label="Quick-copy on drag release")
        self.quick_copy_toggle.set_active(bool(self.settings.get("quick_copy_on_release", False)))
        grid.attach(self.quick_copy_toggle, 0, 7, 2, 1)
        save = Gtk.Button(label="Save settings")
        save.connect("clicked", self.save)
        footer = Gtk.Box(spacing=8)
        footer.pack_start(save, False, False, 0)
        updates_btn = Gtk.Button(label="Check for updates")
        updates_btn.connect("clicked", self.check_for_updates)
        footer.pack_start(updates_btn, False, False, 0)
        quit_button = Gtk.Button(label="Quit")
        quit_button.connect("clicked", lambda *_: self.quit())
        footer.pack_start(quit_button, False, False, 0)
        box.pack_start(footer, False, False, 0)

    def make_indicator(self):
        if self.portal is None:
            return
        try:
            watcher = self.portal.bus.call_sync(
                "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
                "NameHasOwner", GLib.Variant("(s)", ("org.kde.StatusNotifierWatcher",)),
                GLib.VariantType("(b)"), Gio.DBusCallFlags.NONE, 5000, None).unpack()[0]
            if not watcher:
                return
        except GLib.Error:
            return
        module = None
        for name in ("AyatanaAppIndicator3", "AppIndicator3"):
            try:
                gi.require_version(name, "0.1")
                module = importlib.import_module("gi.repository." + name)
                break
            except (ImportError, ValueError):
                continue
        if module is None:
            return
        self.indicator = module.Indicator.new("screen-to-search", "edit-find-symbolic",
                                              module.IndicatorCategory.APPLICATION_STATUS)
        menu = Gtk.Menu()
        for label, callback in (("Capture", self.capture), ("Settings", self.show_settings),
                                ("Quit", self.quit)):
            item = Gtk.MenuItem(label=label)
            item.connect("activate", lambda _item, action=callback: action())
            menu.append(item)
        menu.show_all()
        self.indicator.set_menu(menu)
        self.indicator.set_status(module.IndicatorStatus.ACTIVE)

    def on_window_close(self, *_):
        self.window.hide()
        return True

    def save(self, *_):
        self.settings.update(hold_milliseconds=self.hold.get_value_as_int(),
                             search_engine=self.engine.get_active_text(),
                             translation_language=self.target.get_active_id() or "en",
                             quick_copy_on_release=self.quick_copy_toggle.get_active())
        save_settings(self.settings)

    def start_x11_record(self, *_):
        self._recording_x11 = True
        self.x11_record_btn.set_label("Press any key… (Esc cancels)")

    def on_settings_key_press(self, _win, event):
        if not self._recording_x11:
            return False
        self._recording_x11 = False
        if event.keyval != Gdk.KEY_Escape:
            key_name = Gdk.keyval_name(event.keyval)
            if key_name:
                if self.shortcut:
                    self.shortcut.stop()
                    self.shortcut = None
                self.settings["x11_shortcut"] = key_name
                save_settings(self.settings)
                if self.settings["shortcut_enabled"]:
                    self.start_shortcut()
        self.x11_record_btn.set_label(f"Shortcut: {self.settings['x11_shortcut']} (click to change)")
        return True

    def check_for_updates(self, *_):
        import json
        import urllib.request

        def worker():
            try:
                req = urllib.request.Request(
                    "https://api.github.com/repos/SulkBash/ScreenToSearch/releases/latest",
                    headers={"User-Agent": "ScreenToSearch-Linux", "Accept": "application/vnd.github+json"},
                )
                with urllib.request.urlopen(req, timeout=8) as resp:
                    data = json.loads(resp.read().decode("utf-8"))
                tag = data.get("tag_name", "")
                html_url = data.get("html_url", "https://github.com/SulkBash/ScreenToSearch/releases/latest")
                GLib.idle_add(self.show_update_dialog, tag, html_url)
            except Exception as exc:
                GLib.idle_add(self.error, f"Update check failed: {exc}")

        threading.Thread(target=worker, daemon=True).start()

    def show_update_dialog(self, tag, html_url):
        dialog = Gtk.MessageDialog(
            transient_for=self.window, flags=0,
            message_type=Gtk.MessageType.INFO, buttons=Gtk.ButtonsType.YES_NO,
            text=f"Latest release: {tag}",
        )
        dialog.format_secondary_text("Open the GitHub Releases page (with SHA256SUMS.txt) in your browser?")
        if dialog.run() == Gtk.ResponseType.YES:
            open_url(html_url)
        dialog.destroy()
        return False

    def start_shortcut(self):
        try:
            if not os.environ.get("WAYLAND_DISPLAY"):
                self.shortcut = X11Shortcut(self.shortcut_pressed, self.shortcut_released,
                                            self.settings["x11_shortcut"])
            elif self.portal is not None and self.portal.has_interface("GlobalShortcuts"):
                self.shortcut = Shortcut(self.portal, self.shortcut_pressed, self.shortcut_released)
            else:
                self.shortcut = ExternalShortcut()
            self.shortcut.start()
        except (RuntimeError, GLib.Error, ImportError) as exc:
            if self.shortcut is not None:
                self.shortcut.stop()
            self.shortcut = None
            self.settings["shortcut_enabled"] = False
            save_settings(self.settings)
            self.show_settings()
            self._updating_shortcut = True
            self.shortcut_toggle.set_active(False)
            self._updating_shortcut = False
            self.error("Global shortcut unavailable: " + str(exc))

    def change_x11_shortcut(self, widget):
        key = widget.get_active_text()
        if not key or key == self.settings["x11_shortcut"]:
            return
        if self.shortcut:
            self.shortcut.stop()
            self.shortcut = None
        self.settings["x11_shortcut"] = key
        save_settings(self.settings)
        if self.settings["shortcut_enabled"]:
            self.start_shortcut()

    def toggle_shortcut(self, widget):
        if self._updating_shortcut:
            return
        enabled = widget.get_active()
        self.settings["shortcut_enabled"] = enabled
        save_settings(self.settings)
        if enabled and self.shortcut is None:
            self.start_shortcut()
        elif not enabled and self.shortcut is not None:
            self.shortcut.stop()
            self.shortcut = None

    def configure_shortcut(self, *_):
        try:
            if self.shortcut is None:
                raise RuntimeError("Enable the shortcut first.")
            self.shortcut.configure()
        except (RuntimeError, GLib.Error) as exc:
            self.error(str(exc))

    def toggle_autostart(self, widget):
        if self._updating_startup:
            return
        enabled = widget.get_active()
        try:
            set_autostart(enabled)
            self.settings["launch_at_sign_in"] = enabled
            save_settings(self.settings)
        except (RuntimeError, OSError) as exc:
            self._updating_startup = True
            widget.set_active(not enabled)
            self._updating_startup = False
            self.error(str(exc))

    def show_settings(self):
        if not self._settings_built:
            self.make_settings_window()
            self._settings_built = True
        self.window.show_all()
        self.window.present()

    def error(self, message):
        dialog = Gtk.MessageDialog(transient_for=self.window, flags=0,
                                   message_type=Gtk.MessageType.ERROR, buttons=Gtk.ButtonsType.OK,
                                   text="Screen to Search")
        dialog.format_secondary_text(message)
        dialog.run()
        dialog.destroy()

    def shortcut_pressed(self):
        ms = int(self.settings["hold_milliseconds"])
        if ms <= 0:
            self.capture()
            return
        if self.hold_timer is None:
            self.hold_timer = GLib.timeout_add(ms, self.held_long_enough)

    def shortcut_released(self):
        if self.hold_timer is not None:
            GLib.source_remove(self.hold_timer)
            self.hold_timer = None

    def held_long_enough(self):
        self.hold_timer = None
        self.capture()
        return False

    def capture(self):
        if self.overlays:
            self.overlays[0].present()
            return False
        was_visible = self.window.get_visible()
        self.window.hide()
        while Gtk.events_pending():
            Gtk.main_iteration_do(False)
        owned = False
        path = None
        try:
            path, owned = capture_fullscreen(self.portal)
            pixbuf = GdkPixbuf.Pixbuf.new_from_file(str(path))
            self.restore_settings_after_overlay = was_visible
            screen = Gdk.Screen.get_default()
            geometries = []
            for index in range(screen.get_n_monitors()):
                area = screen.get_monitor_geometry(index)
                geometries.append((area.x, area.y, area.width, area.height))
            crops = monitor_crops(geometries, pixbuf.get_width(), pixbuf.get_height())
            virtual_width = max(x + w for x, _, w, _ in geometries) - min(x for x, _, _, _ in geometries)
            virtual_height = max(y + h for _, y, _, h in geometries) - min(y for _, y, _, _ in geometries)
            screenshot_ratio = pixbuf.get_width() / pixbuf.get_height()
            virtual_ratio = virtual_width / virtual_height
            if len(crops) > 1 and abs(screenshot_ratio / virtual_ratio - 1) < 0.1:
                for index, (x, y, width, height) in enumerate(crops):
                    segment = pixbuf.new_subpixbuf(x, y, width, height)
                    self.overlays.append(CaptureOverlay(self, segment, [], index))
            else:
                self.overlays.append(CaptureOverlay(self, pixbuf, [], None))
                crops = [(0, 0, pixbuf.get_width(), pixbuf.get_height())]
            overlays = tuple(self.overlays)

            def recognize_qr():
                try:
                    codes = find_qr_codes(pixbuf)
                except (ImportError, AttributeError, OSError, RuntimeError, ValueError):
                    return
                for overlay, (x, y, width, height) in zip(overlays, crops):
                    local = []
                    for code in codes:
                        left, top, right, bottom = code.bounds
                        if x <= (left + right) / 2 < x + width and y <= (top + bottom) / 2 < y + height:
                            local.append(QrCode(code.text, (max(0, left - x), max(0, top - y),
                                                            min(width, right - x), min(height, bottom - y))))
                    GLib.idle_add(overlay.set_qr_codes, local)

            def dispatch_words(words):
                for overlay, (x, y, width, height) in zip(overlays, crops):
                    local = [word.offset(-x, -y)
                             for word in words if x <= word.x + word.width / 2 < x + width
                             and y <= word.y + word.height / 2 < y + height]
                    GLib.idle_add(overlay.set_words, local)

            def recognize_screen():
                try:
                    words = recognize_words(str(path), on_partial=dispatch_words)
                except (RuntimeError, ImportError, OSError):
                    words = []
                finally:
                    if owned:
                        path.unlink(missing_ok=True)
                dispatch_words(words)

            threading.Thread(target=recognize_qr, daemon=True).start()
            threading.Thread(target=recognize_screen, daemon=True).start()
        except (RuntimeError, GLib.Error, OSError) as exc:
            if owned and path is not None:
                path.unlink(missing_ok=True)
            self.error(str(exc))
            if was_visible:
                self.window.show_all()
        return False

    def overlay_closed(self, overlay):
        if overlay in self.overlays:
            others = [item for item in self.overlays if item is not overlay]
            self.overlays.clear()
            for item in others:
                item.destroy()
            if self.restore_settings_after_overlay:
                self.window.show_all()
                self.window.present()
            self.restore_settings_after_overlay = False

    def quit(self):
        if self.shortcut:
            self.shortcut.stop()
        Gtk.main_quit()


def run(capture_now=False):
    import fcntl
    import socket

    lock_path, socket_path = runtime_paths()
    with lock_path.open("a+b") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            for attempt in range(10):
                try:
                    send_command("capture" if capture_now else "settings")
                    break
                except RuntimeError:
                    if attempt == 9:
                        raise RuntimeError("The running Screen to Search app did not respond.")
                    time.sleep(0.1)
            return

        socket_path.unlink(missing_ok=True)
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(socket_path))
            os.chmod(socket_path, 0o600)
            server.listen(2)
            server.settimeout(0.5)
            host = WaylandHost(capture_now)
            stopping = threading.Event()

            def accept_commands():
                while not stopping.is_set():
                    try:
                        connection, _ = server.accept()
                    except socket.timeout:
                        continue
                    except OSError:
                        break
                    with connection:
                        command = connection.recv(32)
                    actions = {b"capture": host.capture, b"settings": host.show_settings,
                               b"press": host.shortcut_pressed, b"release": host.shortcut_released}
                    if command in actions and (command not in (b"press", b"release") or
                                               host.settings["shortcut_enabled"]):
                        GLib.idle_add(actions[command])

            threading.Thread(target=accept_commands, daemon=True).start()
            try:
                Gtk.main()
            finally:
                stopping.set()
                socket_path.unlink(missing_ok=True)
