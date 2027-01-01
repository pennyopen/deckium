# SPDX-License-Identifier: MPL-2.0
"""Run with python3 -m unittest discover -s tests on a host with python-gobject."""
from contextlib import ExitStack
import runpy
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

helper = runpy.run_path(str(Path(__file__).resolve().parents[1] / "assets/t3-provider.py"))
ChatStatus = helper["ChatStatus"]


class AccessibilityTree(unittest.TestCase):
    def test_missing_child_refreshes_cache_once(self):
        frame = Mock()
        frame.get_child_count.return_value = 3
        frame.get_child_at_index.side_effect = ["first", None, "composer", None, None]
        self.assertEqual(list(helper["children"](frame)), ["first", "composer"])
        self.assertEqual(frame.clear_cache.call_count, 2)


class ComposerSelection(unittest.TestCase):
    def setUp(self):
        self.trigger = Mock()
        self.trigger.get_child_count.return_value = 0
        self.trigger.get_name.return_value = "GPT-6.3-Astra, Medium · Standard"
        self.trigger.get_state_set.return_value.contains.return_value = True
        self.picker = Mock(return_value=None)
        self.thread = Mock(return_value=("thread", "codex", "codex", "gpt-6.3-astra", "First chat"))
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.dict(
            ChatStatus.poll_composer.__globals__,
            frames_for_t3=lambda: iter([1]), model_button=lambda _: self.trigger,
            provider=self.picker, active_thread=self.thread,
        ))
        stack.enter_context(patch("builtins.print"))
        self.chat = ChatStatus()
        self.chat.refresh_at = float("inf")
        self.chat.data = {"accounts": [
            {"id": "test:" + key, "limits": {"windows": [{"usedPercent": 25}]}}
            for key in ("codex", "antigravity", "githubCopilot")
        ]}

    def check_provider(self, expected):
        self.chat.poll_composer()
        self.assertEqual(self.chat.status["provider"], expected)
        self.assertEqual(self.chat.status["usage"]["instance"], expected)
        self.chat.poll_usage()
        self.assertEqual(self.chat.status["provider"], expected)

    def test_title_changes_with_same_model_and_no_limits(self):
        self.chat.data = None
        self.chat.poll_composer()
        self.assertEqual(self.chat.status["title"], "First chat")
        for raw, expected in [("Another\n  chat", "Another chat"), ("Renamed", "Renamed"), (None, None)]:
            self.thread.return_value = ("other", "codex", "codex", "gpt-6.3-astra", raw)
            self.chat.poll_usage()
            self.assertEqual(self.chat.status["title"], expected)

    def test_unsent_selection_and_return_to_saved_model(self):
        self.check_provider("codex")
        self.picker.return_value = ("antigravity", ["Gemini Helium"])
        self.check_provider("codex")
        self.trigger.get_name.return_value = "Gemini Helium, Extra"
        self.check_provider("antigravity")
        self.trigger.get_name.return_value = "GPT-6.3-Astra, Medium · Standard"
        self.check_provider("codex")

    def test_reopening_with_an_unsent_model(self):
        self.trigger.get_name.return_value = "Gemini Hydrogen, High"
        self.check_provider("antigravity")
        self.trigger.get_name.return_value = "Auto"
        self.check_provider("githubCopilot")

    def test_picker_takes_precedence_for_shared_models(self):
        self.check_provider("codex")
        self.picker.return_value = ("githubCopilot", ["GPT-6 Luna"])
        self.check_provider("codex")
        self.trigger.get_name.return_value = "GPT-6-Luna, High"
        self.check_provider("githubCopilot")
        self.thread.return_value = ("other", "codex", "codex", "gpt-6-luna", "Other chat")
        self.chat.poll_usage()
        self.check_provider("codex")
