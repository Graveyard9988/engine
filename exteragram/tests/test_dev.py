import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from subprocess import CompletedProcess

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import dev


class DeveloperMode(unittest.TestCase):
    @patch("dev.subprocess.run")
    def test_transfer_and_review(self, shell):
        shell.side_effect = [CompletedProcess([], 0, b"", b""),
                             CompletedProcess([], 0, b'Broadcast completed: result=0, data="{"ok":true}"', b"")]
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "my plugin.plugin"
            file.write_bytes(b"example")
            result = dev.run(["adb", "-s", "phone"], "test.app", "review", file)
        self.assertTrue(result["ok"])
        transfer, review = shell.call_args_list
        self.assertEqual(transfer.kwargs["input"], b"example")
        self.assertEqual(transfer.args[0][-1], "content://test.app.plugindev/" + review.args[0][-1])
        self.assertIn("extera", review.args[0])
        self.assertIn("review", review.args[0])

    @patch("dev.subprocess.run")
    def test_refusal_stops_install(self, shell):
        shell.return_value = CompletedProcess([], 0, b"", b"SecurityException: disabled")
        with tempfile.TemporaryDirectory() as directory:
            file = Path(directory) / "sample.plugin"
            file.write_bytes(b"example")
            with self.assertRaisesRegex(ValueError, "disabled"):
                dev.run(["adb"], "test.app", "install", file)
        shell.assert_called_once()

    @patch("dev.subprocess.run")
    def test_reject_invalid_ids(self, shell):
        for target in ["../foo", "foo;bar", "bad id", ""]:
            with self.assertRaises(ValueError):
                dev.run(["adb"], "test.app", "remove", target)
        shell.assert_not_called()
