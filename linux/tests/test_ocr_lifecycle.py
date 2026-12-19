"""Shared Linux/macOS OCR cache lifecycle without native OCR dependencies."""

from pathlib import Path
import sys
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import v6_ocr


class OcrLifecycleTests(unittest.TestCase):
    def setUp(self):
        for name, value in (("_engine", None), ("_idle_timer", None), ("_generation", 0)):
            patcher = patch.object(v6_ocr, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.factory = patch.object(v6_ocr, "_create_engine").start()
        self.timer = patch.object(v6_ocr.threading, "Timer").start()
        self.addCleanup(patch.stopall)

    def test_load_reuse_release_and_reload(self):
        first, second = Mock(), Mock()
        self.factory.side_effect = [first, second]
        self.assertIsNone(v6_ocr._engine)
        v6_ocr._run_ocr("first", include_characters=True)
        v6_ocr._run_ocr("second")
        self.assertEqual(self.factory.call_count, 1)
        self.assertEqual(first.call_count, 2)
        first.assert_any_call("first", use_cls=False, return_word_box=True, return_single_char_box=True)
        first.assert_any_call("second", use_cls=False, return_word_box=True, return_single_char_box=False)
        self.assertTrue(self.timer.return_value.daemon)
        generation = v6_ocr._generation
        v6_ocr._release_idle_engine(generation)
        self.assertIsNone(v6_ocr._engine)
        self.assertIsNone(v6_ocr._idle_timer)
        v6_ocr._run_ocr("third")
        self.assertIs(v6_ocr._engine, second)

    def test_canceled_callback_cannot_release_new_request(self):
        v6_ocr._run_ocr("first")
        stale_generation = v6_ocr._generation
        v6_ocr._run_ocr("second")
        self.timer.return_value.cancel.assert_called_once()
        v6_ocr._release_idle_engine(stale_generation)
        self.assertIs(v6_ocr._engine, self.factory.return_value)

    def test_request_owns_lock_and_failed_request_still_expires(self):
        def fail(*_args, **_kwargs):
            self.assertFalse(v6_ocr._engine_lock.acquire(blocking=False))
            raise ValueError("bad image")
        self.factory.return_value.side_effect = fail
        with self.assertRaises(ValueError):
            v6_ocr._run_ocr("invalid")
        self.timer.return_value.start.assert_called_once()
        v6_ocr._release_idle_engine(v6_ocr._generation)
        self.assertIsNone(v6_ocr._engine)

    def test_failed_initialization_can_retry_without_idle_timer(self):
        self.factory.side_effect = [RuntimeError("missing model"), Mock()]
        with self.assertRaises(RuntimeError):
            v6_ocr._run_ocr("first")
        self.timer.assert_not_called()
        v6_ocr._run_ocr("retry")
        self.assertIsNotNone(v6_ocr._engine)

    def test_native_helper_streaming_and_idle_restart(self):
        import io
        import json

        class FakeProc:
            def __init__(self, lines):
                self.stdin = io.BytesIO()
                self.stdout = io.BytesIO(b"".join(line.encode("utf-8") + b"\n" for line in lines))
                self._alive = True

            def poll(self):
                return None if self._alive else 0

            def terminate(self):
                self._alive = False

        partial_line = json.dumps({
            "partial": True,
            "words": [{"text": "Near", "x": 10, "y": 20, "width": 40, "height": 18, "line": [0, 0, 0]}],
        })
        final_line = json.dumps({
            "partial": False,
            "words": [
                {"text": "Near", "x": 10, "y": 20, "width": 40, "height": 18, "line": [0, 0, 0]},
                {"text": "Cursor", "x": 55, "y": 20, "width": 52, "height": 18, "line": [0, 0, 0], "spaceBefore": True},
            ],
        })
        # First process emits EOF (simulating 60s idle exit), second streams partial + final.
        procs = [FakeProc([]), FakeProc([partial_line, final_line])]
        partials = []
        worker = v6_ocr._NativeOcrWorker()
        with patch.object(v6_ocr.subprocess, "Popen", side_effect=procs):
            words = worker.recognize(
                Path("/fake/OcrHelper"),
                "/tmp/shot.png",
                focus=(15, 25),
                on_partial=partials.append,
            )
        worker.shutdown()
        self.assertEqual(len(partials), 1)
        self.assertEqual([w.text for w in partials[0]], ["Near"])
        self.assertEqual([w.text for w in words], ["Near", "Cursor"])


if __name__ == "__main__":
    unittest.main()
