import runpy
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
require_successful_main = runpy.run_path(str(TOOLS / "release.py"))["require_successful_main"]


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

    def test_release_help_probe_matches_current_usage_heading(self):
        source = (TOOLS / "release.py").read_text(encoding="utf-8")
        self.assertIn('"Usage" not in help_text', source)
        self.assertNotIn('"Usage:" not in help_text', source)


if __name__ == "__main__":
    unittest.main()
