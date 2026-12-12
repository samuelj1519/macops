import os
import random
import runpy
import tempfile
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
release = runpy.run_path(str(TOOLS / "release.py"))
require_successful_main = release["require_successful_main"]


class ReleaseTests(unittest.TestCase):
    def test_release_requires_successful_main_ci(self):
        commit = "a" * 40
        info = {
            "headSha": commit,
            "headBranch": "main",
            "event": "push",
            "status": "completed",
            "conclusion": "success",
            "jobs": [
                {"name": "checks", "conclusion": "success"},
                {"name": "audit", "conclusion": "success"},
            ],
        }
        require_successful_main(info, commit)
        for fields in (
            {"headSha": "b" * 40},
            {"headBranch": "feature"},
            {"event": "pull_request"},
            {"status": "in_progress"},
            {"conclusion": "failure"},
            {"jobs": []},
            {"jobs": [{"name": "checks", "conclusion": "success"}]},
            {"jobs": [{"name": "checks", "conclusion": "skipped"}, {"name": "audit", "conclusion": "success"}]},
            {"jobs": [info["jobs"][0], info["jobs"][0], info["jobs"][1]]},
        ):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                require_successful_main({**info, **fields}, commit)

    def test_prop_help_requires_a_command_heading_and_unmodified_home(self):
        raw = os.getenv("MO_PROP_SEED", "1292").strip()
        seed = int(raw, 16 if raw.lower().startswith("0x") else 10)
        self.assertIn(seed, range(1 << 64))
        rng = random.Random(seed)
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            for i in range(60):
                heading = rng.choice(["Usage", "用法", "Usage:", ""])
                command = rng.choice(["mo config list", "mo lang", ""])
                dirty = rng.choice([True, False])
                marker = home / str(i)
                if dirty:
                    marker.touch()
                text = f"{heading}\n{' ' * rng.randrange(12)}{command}\n"
                with self.subTest(seed=seed, text=text, dirty=dirty):
                    if heading and command and not dirty:
                        release["check_help"](text, home)
                    else:
                        with self.assertRaises(ValueError):
                            release["check_help"](text, home)
                marker.unlink(missing_ok=True)

    def test_release_help_probe_matches_current_usage_heading(self):
        source = (TOOLS / "release.py").read_text(encoding="utf-8")
        self.assertIn('"Usage" not in help_text', source)
        self.assertNotIn('"Usage:" not in help_text', source)


if __name__ == "__main__":
    unittest.main()
