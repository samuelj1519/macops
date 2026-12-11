import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check_public_source import findings


class PublicSourceTests(unittest.TestCase):
    def test_deleted_tracked_reports_do_not_exempt_remaining_files(self):
        checker = Path(__file__).resolve().parents[1] / "check_public_source.py"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            report = root / "report.md"
            source = root / "source.md"
            for path in (report, source):
                path.write_text("/Users" + "/example/Documents\n")
            subprocess.run(["git", "add", "report.md", "source.md"], cwd=root, check=True)
            report.unlink()
            command = [sys.executable, "-B", str(checker)]
            result = subprocess.run(command, cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn("source.md", result.stderr)
            self.assertNotIn("report.md", result.stderr)
            source.write_text("public source\n")
            subprocess.run(command, cwd=root, check=True)

    def test_reports_sensitive_shape_without_echoing_the_value(self):
        token = "ghp" + "_" + "a" * 32
        self.assertEqual(list(findings("README.md", [token])), [(1, "credential pattern")])

    def test_rejects_literal_user_paths_outside_fixtures(self):
        path = "/Users" + "/example/Documents"
        self.assertEqual(list(findings("README.md", [path])), [(1, "literal account path")])
        self.assertEqual(list(findings("crates/app/tests/cli.rs", [path])), [])

    def test_fixture_exceptions_do_not_hide_arbitrary_credentials(self):
        url = "https://example:other@" + "invalid.test/path"
        reasons = {reason for _, reason in findings("crates/app/tests/cli.rs", [url])}
        self.assertIn("credential in URL", reasons)

    def test_works_in_isolated_tree_without_git_metadata(self):
        checker_src = Path(__file__).resolve().parents[1] / "check_public_source.py"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            tools_dir = root / "tools"
            tools_dir.mkdir()
            checker = tools_dir / "check_public_source.py"
            checker.write_text(checker_src.read_text(encoding="utf-8"), encoding="utf-8")
            (root / "target").mkdir()
            (root / "target" / "ignored.txt").write_text("/Users" + "/example/build\n")
            readme = root / "README.md"
            readme.write_text("/Users" + "/example/Documents\n")
            command = [sys.executable, "-B", str(checker)]
            result = subprocess.run(command, cwd=root, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn("README.md", result.stderr)
            self.assertNotIn("target/ignored.txt", result.stderr)
            readme.write_text("clean public source\n")
            subprocess.run(command, cwd=root, check=True)

            secret_dir = root / "external_dir"
            secret_dir.mkdir()
            symlink_dir = root / "linked_dir"
            symlink_dir.symlink_to(secret_dir)
            sym_result = subprocess.run(command, cwd=root, capture_output=True, text=True)
            self.assertEqual(sym_result.returncode, 1)
            self.assertIn("linked_dir: local data or sensitive file type", sym_result.stderr)
