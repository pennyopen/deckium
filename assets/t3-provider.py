# SPDX-License-Identifier: MPL-2.0
"""Report T3 picker rows or the active chat’s title, model, effort and usage limits."""
import json
import math
from datetime import datetime
import sys
import os
from pathlib import Path
import sqlite3
import subprocess
import threading
import time
import re
from contextlib import closing
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

APPS = {"t3 code", "t3 code (beta)", "t3code", "t3-code", "com.t3tools.t3code"}
PROVIDERS = {
    "Favorites": "favorites",
    "Codex": "codex",
    "Claude": "claudeAgent",
    "Claude Code": "claudeAgent",
    "GitHub Copilot": "githubCopilot",
    "Antigravity": "antigravity",
}
ROLES = [Atspi.Role.TOGGLE_BUTTON, Atspi.Role.PUSH_BUTTON]


def children(node):
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child is None:
            # Electron can expose a cached child count before the child exists.
            # Refresh this node so later polls don't keep seeing an empty frame.
            node.clear_cache()
            child = node.get_child_at_index(index)
        if child:
            yield child


def buttons(frame):
    # T3 mounts the picker near the end of the document. Walk backwards
    # and avoid descending into text content or other buttons.
    stack = [frame]
    for _ in range(5000):
        if not stack:
            break
        node = stack.pop()
        role = node.get_role()
        if role in ROLES:
            yield node
        elif role not in (Atspi.Role.PARAGRAPH, Atspi.Role.TEXT, Atspi.Role.ENTRY):
            stack.extend(children(node))


def descendants(node, role, depth):
    if depth:
        for child in children(node):
            if child.get_role() == role:
                yield child
            else:
                yield from descendants(child, role, depth - 1)


def model_slots(button):
    # Stay inside the provider toolbar's picker, never the chat or sidebar.
    toolbar = button
    for _ in range(6):
        toolbar = toolbar.get_parent()
        if not toolbar:
            return []
        if toolbar.get_role() == Atspi.Role.TOOL_BAR:
            break
    else:
        return []
    for box in descendants(toolbar.get_parent(), Atspi.Role.LIST_BOX, 3):
        names = []
        for row in descendants(box, Atspi.Role.LIST_ITEM, 4):
            if not row.get_name().endswith(f"Ctrl+{len(names) + 1}"):
                continue
            # The full accessible name also contains provider and favorite controls.
            label = next(descendants(row, Atspi.Role.STATIC, 3), None)
            if not label or not label.get_name():
                return []
            names.append(label.get_name()[:96])
            if len(names) == 6:
                break
        return names
    return []


def frames_for_t3():
    for app in children(Atspi.get_desktop(0)):
        if (app.get_name() or "").lower() not in APPS:
            continue
        frames = list(children(app))
        for frame in frames:
            if len(frames) > 1 and not frame.get_state_set().contains(Atspi.StateType.ACTIVE):
                continue
            yield frame


def provider():
    for frame in frames_for_t3():
        for button in buttons(frame):
            states = button.get_state_set()
            if states.contains(Atspi.StateType.PRESSED) or states.contains(Atspi.StateType.CHECKED):
                name = PROVIDERS.get(button.get_name())
                if name:
                    return name, model_slots(button)


def effort_label(button):
    # T3 can render bars instead of an effort label. In both modes the
    # accessible name includes the traits, e.g. "GPT-6, Persistent · Standard".
    detail = (button.get_name() or "").partition(", ")[2]
    traits = [part.strip() for part in detail.split("·")]
    for trait in traits:
        if trait.casefold() in {
            "none", "minimal", "low", "medium", "high", "extra high", "xhigh",
            "max", "maximum", "extra", "persistent", "ultrathink", "ultracode",
            "thinking on", "thinking off", "auto", "dynamic",
        }:
            return trait
    # Provider-specific effort names may only appear in the visible suffix.
    # Skip the model itself, speed and context-window labels.
    labels = [c.get_name() for c in children(button) if c.get_role() == Atspi.Role.STATIC]
    if len(labels) >= 2:
        suffix = (labels[1] or "").strip()
        if (suffix and suffix.casefold() not in {"standard", "fast", "ultrafast"}
                and not re.fullmatch(r"[\d.,]+\s*[kKmM]?", suffix)):
            return suffix[:32]
    return None


def model_name(button, effort):
    # The first text run matches the compact composer label ("6.3 Astra").
    # With icon-only controls, strip the effort and speed from the full name.
    name = (button.get_name() or "").partition(", ")[0].strip()
    for child in children(button):
        if child.get_role() == Atspi.Role.STATIC:
            label = (child.get_name() or "").strip()
            if label and label != effort:
                name = label
            break
    return name[:96] or None


def model_button(frame):
    for button in buttons(frame):
        states = button.get_state_set()
        if not (states.contains(Atspi.StateType.HAS_POPUP)
                and states.contains(Atspi.StateType.SHOWING)):
            continue
        if "group/model-trigger" in button.get_attributes().get("class", "").split():
            return button


def userdata():
    return Path(os.environ.get("T3CODE_HOME", Path.home() / ".t3")) / "userdata"


def active_thread():
    # Resolve the current route to thread metadata without reading messages.
    db = (userdata() / "statev2.sqlite").absolute().as_uri() + "?mode=ro"
    for frame in frames_for_t3():
        for doc in descendants(frame, Atspi.Role.DOCUMENT_WEB, 8):
            uri = doc.get_document_attribute_value("URI") or ""
            route = re.match(r"^t3code://app/#/[\da-f-]+/([\da-f-]{36})(?:[/?#]|$)", uri)
            if route:
                with closing(sqlite3.connect(db, uri=True, timeout=0.1)) as conn:
                    row = conn.execute(
                        "SELECT provider_instance_id, default_provider, "
                        "json_extract(payload_json, '$.modelSelection.model'), title "
                        "FROM orchestration_v2_projection_threads "
                        "WHERE thread_id = ?", (route[1],)
                    ).fetchone()
                    if row:
                        return route[1], *row
    return None, None, None, None, None


def model_key(name):
    # The composer, picker and thread use different separators for the same model.
    return re.sub(r"[^a-z0-9]", "", (name or "").casefold())


def selected_driver(model, saved, driver, picked):
    if not model:
        return driver
    if picked:
        return picked
    if model == model_key(saved):
        return driver
    # A draft can already be selected when Deckium gains focus, before
    # the picker is seen. T3 persists the thread selection only on send.
    if model.startswith("gemini"):
        return "antigravity"
    if model.startswith("gpt"):
        return "codex"
    if model.startswith("claude"):
        return "claudeAgent"
    if model in {"auto", "copilotauto"}:
        return "githubCopilot"
    return driver


def reset_countdown(timestamp, now):
    if not isinstance(timestamp, str):
        return None
    try:
        reset = datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
        if reset.tzinfo is None:
            return None
        seconds = math.ceil(reset.timestamp() - now)
    except (ValueError, OverflowError, OSError):
        return None
    if seconds <= 0:
        return None
    if seconds < 60:
        return f"{seconds}s"
    if seconds >= 86400:
        days, hours = divmod(math.ceil(seconds / 3600), 24)
        return f"{days}d {hours}h" if hours else f"{days}d"
    hours, minutes = divmod(math.ceil(seconds / 60), 60)
    if not hours:
        return f"{minutes}m"
    return f"{hours}h {minutes}m" if minutes else f"{hours}h"


def limits(data, instance, show_used):
    accounts = [a for a in data["accounts"] if a["id"].endswith(":" + instance)]
    if len(accounts) != 1:
        return None
    windows = (accounts[0].get("limits") or {}).get("windows") or []
    rows = []
    now = time.time()
    for window in windows:
        used = window.get("usedPercent")
        remaining = window.get("remainingPercent")
        if not isinstance(used, (int, float)) or not 0 <= used <= 100:
            if not isinstance(remaining, (int, float)) or not 0 <= remaining <= 100:
                continue
            used = 100 - remaining
        if not isinstance(remaining, (int, float)) or not 0 <= remaining <= 100:
            remaining = 100 - used
        label = (window.get("label") or "Usage")[:24]
        rows.append(dict(id=window.get("id") or label, label=label,
                         countdown=reset_countdown(window.get("resetsAt"), now),
                         used=int(used + 0.5), remaining=int(remaining + 0.5)))
    if rows:
        return dict(instance=instance, show_used=show_used, windows=rows)


class ChatStatus:
    def __init__(self):
        self.show_used = False
        self.refresh_at = 0
        self.data = None
        self.frame = None
        self.trigger = None
        self.retry_at = 0
        self.model = ""
        self.picker_rows = {}
        self.selection = None
        self.status = {"title": None, "model": None, "provider": None, "effort": None, "usage": None}

    def update(self, **changes):
        if any(self.status[key] != value for key, value in changes.items()):
            self.status.update(changes)
            print(json.dumps(self.status), flush=True)

    def poll_composer(self):
        try:
            # A background window can keep a visible model button of its own.
            frame = next(frames_for_t3(), None)
            if frame != self.frame:
                self.frame, self.trigger, self.retry_at = frame, None, 0
                self.picker_rows.clear()
            if self.trigger and not self.trigger.get_state_set().contains(Atspi.StateType.SHOWING):
                self.trigger = None
            if frame and not self.trigger and time.monotonic() >= self.retry_at:
                self.trigger = model_button(frame)
                # Avoid walking the whole window five times a second in Settings.
                self.retry_at = 0 if self.trigger else time.monotonic() + 1
            effort = effort_label(self.trigger) if self.trigger else None
            model = model_name(self.trigger, effort) if self.trigger else None
            full = (self.trigger.get_name() or "").partition(", ")[0] if self.trigger else ""
            current = model_key(full or model)
            expanded = self.trigger and self.trigger.get_state_set().contains(Atspi.StateType.EXPANDED)
            if expanded:
                tab = provider()
                if tab:
                    self.picker_rows = {model_key(name): tab[0] for name in tab[1]
                                        if tab[0] != "favorites"}
            if current != self.model or model != self.status["model"]:
                # A tab is only a candidate until the composer actually changes.
                self.model = current
                picked = self.picker_rows.get(current) or self.picker_rows.get(model_key(model))
                self.poll_usage(picked=picked, model=model, effort=effort)
            else:
                self.update(effort=effort)
            if not expanded:
                self.picker_rows.clear()
        except GLib.Error:
            self.trigger = None
        return True

    def fetch_limits(self):
        # A slow T3 CLI call must not block effort changes on the GLib loop.
        try:
            data = json.loads(subprocess.check_output(
                ["t3", "usage", "limits"], timeout=5, stdin=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL))
        except (OSError, subprocess.SubprocessError, ValueError):
            data = None
        GLib.idle_add(self.set_limits, data)

    def set_limits(self, data):
        self.data = data
        self.poll_usage()
        return False

    def poll_usage(self, picked=None, **changes):
        reading = driver = title = None
        try:
            thread, instance, driver, saved, title = active_thread()
            title = " ".join((title or "").split())[:160] or None
            if picked:
                self.selection = (thread, self.model, picked)
            elif self.selection and self.selection[:2] == (thread, self.model):
                picked = self.selection[2]
            else:
                self.selection = None
            selected = selected_driver(self.model, saved, driver, picked)
            if selected != driver:
                instance = driver = selected
            if instance and time.monotonic() >= self.refresh_at:
                self.refresh_at = time.monotonic() + 30
                threading.Thread(target=self.fetch_limits, daemon=True).start()
            if instance and self.data:
                try:
                    settings = json.loads((userdata() / "client-settings.json").read_text())
                    self.show_used = settings.get("usageLimitsShowUsed") is True
                except (OSError, ValueError):
                    pass  # Keep the last setting during a settings file rewrite.
                reading = limits(self.data, instance, self.show_used)
        except (GLib.Error, sqlite3.Error, OSError,
                TypeError, KeyError, ValueError, AttributeError):
            pass
        self.update(title=title, provider=driver, usage=reading, **changes)
        return True


def poll_picker():
    try:
        current = provider()
        if current:
            print(json.dumps(current), flush=True)
    except GLib.Error:
        pass  # The picker or window can disappear during a scan.
    return True


def main():
    Atspi.set_timeout(300, 600)
    loop = GLib.MainLoop()
    GLib.io_add_watch(sys.stdin, GLib.IOCondition.HUP, lambda *_: loop.quit())
    if sys.argv[1:] == ["chat"]:
        chat = ChatStatus()
        chat.poll_composer()
        if not chat.status["model"]:
            chat.poll_usage()
        GLib.timeout_add(200, chat.poll_composer)
        GLib.timeout_add(1000, chat.poll_usage)
    else:
        poll_picker()
        GLib.timeout_add(350, poll_picker)
    loop.run()


if __name__ == "__main__":
    main()
