import os
import random
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check_test_guard import check_diff, ci_ranges, is_guarded_test_path, load_allowlist


def _git(root: Path, *args: str) -> None:
    subprocess.run(
        ["git", *args],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )


def _init_repo(root: Path) -> None:
    _git(root, "init", "-q")
    _git(root, "config", "user.email", "test@example.com")
    _git(root, "config", "user.name", "Test User")
    rs_test = root / "crates" / "app" / "tests" / "cli.rs"
    rs_test.parent.mkdir(parents=True)
    rs_test.write_text(
        "#[test]\nfn one() {\n    assert_eq!(1, 1);\n}\n\n"
        "#[test]\nfn two() {\n    assert!(true);\n}\n",
        encoding="utf-8",
    )
    py_test = root / "tools" / "tests" / "test_sample.py"
    py_test.parent.mkdir(parents=True)
    py_test.write_text(
        "import unittest\n\nclass T(unittest.TestCase):\n"
        "    def test_a(self):\n        self.assertEqual(1, 1)\n",
        encoding="utf-8",
    )
    _git(root, "add", ".")
    _git(root, "commit", "-q", "-m", "init")


class CheckTestGuardTests(unittest.TestCase):
    def test_ci_checks_entire_push_and_does_not_guess_missing_bases(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            guard = Path(__file__).resolve().parents[1] / "check_test_guard.py"
            def run(*options):
                return subprocess.run(
                    [sys.executable, "-B", str(guard), *options],
                    cwd=root, capture_output=True, text=True,
                )

            initial = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            zero = "0" * 40
            first = run("--push-before", zero)
            self.assertEqual(first.returncode, 0, first.stderr)
            self.assertIn("initial", first.stdout)
            test_file = root / "crates/app/tests/cli.rs"
            test_file.write_text("#[test]\nfn one() { assert!(true); }\n", encoding="utf-8")
            _git(root, "commit", "-qam", "weaken")
            (root / "README.md").write_text("docs\n", encoding="utf-8")
            _git(root, "add", "README.md")
            _git(root, "commit", "-qm", "docs")
            for mode, base in [("--push-before", initial), ("--pr-base", initial), ("--push-before", zero)]:
                result = run(mode, base)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn("test count decreased", result.stderr)
            for mode in ["--push-before", "--pr-base"]:
                for missing in ["f" * 40, ""]:
                    failed = run(mode, missing)
                    self.assertEqual(failed.returncode, 1, failed.stderr)
                    self.assertIn("unavailable", failed.stderr)
            parent = subprocess.check_output(["git", "rev-parse", "HEAD^"], cwd=root, text=True).strip()
            for mode in ["--push-before", "--pr-base"]:
                self.assertEqual(run(mode, parent).returncode, 0)

    def test_prop_push_history_includes_a_weakening_at_any_position(self):
        raw = os.getenv("MO_PROP_SEED", "1293").strip()
        seed = int(raw, 16 if raw.lower().startswith("0x") else 10)
        self.assertIn(seed, range(1 << 64))
        rng = random.Random(seed)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            path = root / "crates/app/tests/cli.rs"
            original = path.read_text()
            for i in range(5):
                base = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
                size = rng.randrange(2, 6)
                lost = rng.randrange(size) if i else None
                for j in range(size):
                    if j == lost:
                        path.write_text(original.replace("assert!(true);", ""))
                    (root / "README.md").write_text(f"doc {i}.{j}")
                    _git(root, "add", ".")
                    _git(root, "commit", "-qm", f"change {j}")
                with self.subTest(seed=seed, size=size, lost=lost):
                    for before, pr in [(base, None), (None, base), ("0" * 40, None)]:
                        pairs = ci_ranges(root, before, pr)
                        rejected = any(check_diff(root, base=a, head=b)[0] for a, b in pairs)
                        self.assertEqual(rejected, lost is not None)
                path.write_text(original)
                _git(root, "commit", "--allow-empty", "-qam", "restore fixture")

    def test_recognizes_rust_and_python_test_paths(self):
        self.assertEqual(is_guarded_test_path("crates/app/tests/cli.rs"), "rust")
        self.assertEqual(is_guarded_test_path("crates/app/tests/unit/i18n.rs"), "rust")
        self.assertEqual(is_guarded_test_path("crates/app/src/dispatch/tests.rs"), "rust")
        self.assertEqual(is_guarded_test_path("crates/app/src/native_app/cask_tests.rs"), "rust")
        self.assertEqual(is_guarded_test_path("tools/tests/test_docs.py"), "python")
        self.assertIsNone(is_guarded_test_path("crates/app/src/cli.rs"))
        self.assertIsNone(is_guarded_test_path("tools/check_health.py"))

    def test_allows_adding_tests_and_assertions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            rs_test = root / "crates/app/tests/cli.rs"
            rs_test.write_text(
                rs_test.read_text(encoding="utf-8")
                + '\n#[test]\n#[ignore = "native"]\nfn three() {\n    assert_ne!(1, 2);\n}\n',
                encoding="utf-8",
            )
            violations, checked = check_diff(root, base="HEAD")
            self.assertEqual(checked, 1)
            self.assertEqual(violations, [])

    def test_blocks_non_native_ignore_and_commented_out_assertions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            rs_test = root / "crates/app/tests/cli.rs"
            rs_test.write_text(
                '#[test]\n#[ignore = "flaky"]\nfn one() {\n    // assert_eq!(1, 1);\n}\n\n'
                "#[test]\nfn two() {\n    /* assert!(true); */\n}\n",
                encoding="utf-8",
            )
            py_test = root / "tools/tests/test_sample.py"
            py_test.write_text(
                "import unittest\nfrom unittest import skip\n\nclass T(unittest.TestCase):\n"
                "    @skip('temporarily disabled')\n"
                "    def test_a(self):\n        # self.assertEqual(1, 1)\n        self.skipTest('nope')\n",
                encoding="utf-8",
            )
            violations, checked = check_diff(root, base="HEAD")
            self.assertEqual(checked, 2)
            joined = "\n".join(violations)
            self.assertIn('#[ignore = "flaky"]', joined)
            self.assertIn("assertion count decreased (2 -> 0)", joined)
            self.assertIn("@skip('temporarily disabled')", joined)
            self.assertIn("self.skipTest('nope')", joined)
            self.assertIn("assertion count decreased (1 -> 0)", joined)

    def test_blocks_unwiring_cfg_test_module_in_prod_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            src = root / "crates" / "app" / "src" / "lib.rs"
            src.parent.mkdir(parents=True)
            src.write_text(
                '#[cfg(test)]\n#[path = "../tests/unit/i18n.rs"]\nmod i18n_tests;\n',
                encoding="utf-8",
            )
            _git(root, "add", "crates/app/src/lib.rs")
            _git(root, "commit", "-q", "-m", "wire test mod")

            src.write_text("// test module unwired\n", encoding="utf-8")
            violations, _ = check_diff(root, base="HEAD")
            self.assertIn("#[cfg(test)] wiring count decreased (1 -> 0)", "\n".join(violations))

    def test_blocks_rust_test_deletion_skip_and_assertion_removal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            rs_test = root / "crates/app/tests/cli.rs"
            rs_test.write_text(
                "#[test]\n#[ignore]\nfn one() {\n    let _ = 1;\n}\n",
                encoding="utf-8",
            )
            violations, checked = check_diff(root, base="HEAD")
            self.assertEqual(checked, 1)
            joined = "\n".join(violations)
            self.assertIn("added test skip/disable directive", joined)
            self.assertIn("test count decreased (2 -> 1)", joined)
            self.assertIn("assertion count decreased (2 -> 0)", joined)

    def test_blocks_deleting_guarded_file_and_python_skip(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            (root / "crates/app/tests/cli.rs").unlink()
            py_test = root / "tools/tests/test_sample.py"
            py_test.write_text(
                "import unittest\n\nclass T(unittest.TestCase):\n"
                "    @unittest.skip('flaky')\n"
                "    def test_a(self):\n        self.assertEqual(1, 1)\n",
                encoding="utf-8",
            )
            violations, checked = check_diff(root, base="HEAD")
            self.assertEqual(checked, 2)
            joined = "\n".join(violations)
            self.assertIn("guarded rust test file deleted", joined)
            self.assertIn("added test skip/disable directive", joined)

    def test_project_migrations_never_exempt_live_files(self):
        root = Path(__file__).resolve().parents[2]
        for retired in load_allowlist(root / ".devnorm" / "test-guard-allow.txt"):
            with self.subTest(retired=retired):
                self.assertFalse(os.path.lexists(root / retired))

    def test_supports_staged_mode_and_allowlist(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            rs_test = root / "crates/app/tests/cli.rs"
            rs_test.write_text("#[test]\nfn one() {\n    assert_eq!(1, 1);\n}\n", encoding="utf-8")
            _git(root, "add", "crates/app/tests/cli.rs")

            violations, _ = check_diff(root, staged=True)
            self.assertTrue(violations)

            # Candidate-only allowlist entry (not in trusted base HEAD) MUST NOT exempt the diff.
            allow = root / ".devnorm" / "test-guard-allow.txt"
            allow.parent.mkdir()
            allow.write_text("# candidate self-approval\ncrates/app/tests/cli.rs\n", encoding="utf-8")
            _git(root, "add", ".devnorm/test-guard-allow.txt")
            violations_self, checked_self = check_diff(root, staged=True, allow_file=allow)
            self.assertTrue(violations_self)
            self.assertEqual(checked_self, 1)

            # Only an allowlist entry already committed in the trusted base exempts the migration.
            _git(root, "reset", "-q", "HEAD", "crates/app/tests/cli.rs")
            _git(root, "checkout", "--", "crates/app/tests/cli.rs")
            _git(root, "commit", "-q", "-m", "approve retired path on base")
            rs_test.write_text("#[test]\nfn one() {\n    assert_eq!(1, 1);\n}\n", encoding="utf-8")
            _git(root, "add", "crates/app/tests/cli.rs")
            violations_allowed, checked_allowed = check_diff(root, staged=True, allow_file=allow)
            self.assertEqual(violations_allowed, [])
            self.assertEqual(checked_allowed, 0)

    def test_blocks_deleting_or_weakening_check_prop_only_file_and_candidate_allowlist(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_repo(root)
            prop_file = root / "crates" / "app" / "tests" / "prop_only.rs"
            prop_file.write_text(
                '#[test]\nfn prop_x() {\n    property::check_prop("x", 1, 2, |r| r.bool(), |_| Ok(()));\n}\n',
                encoding="utf-8",
            )
            _git(root, "add", "crates/app/tests/prop_only.rs")
            _git(root, "commit", "-q", "-m", "add check_prop-only test")
            base = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Removing the check_prop call without removing #[test] must fail assertion guard.
            prop_file.write_text("#[test]\nfn prop_x() {\n    let _ = 1;\n}\n", encoding="utf-8")
            weak_violations, weak_checked = check_diff(root, base=base)
            self.assertEqual(weak_checked, 1)
            self.assertIn("assertion count decreased (1 -> 0)", "\n".join(weak_violations))

            # Deleting the check_prop-only file while self-approving in candidate allowlist must fail.
            prop_file.unlink()
            allow = root / ".devnorm" / "test-guard-allow.txt"
            allow.parent.mkdir(exist_ok=True)
            allow.write_text("crates/app/tests/prop_only.rs\n", encoding="utf-8")
            _git(root, "add", "-A")
            _git(root, "commit", "-q", "-m", "delete prop_only with candidate allowlist")

            guard = Path(__file__).resolve().parents[1] / "check_test_guard.py"
            for mode in ["--pr-base", "--push-before"]:
                proc = subprocess.run(
                    [sys.executable, "-B", str(guard), mode, base],
                    cwd=root,
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(proc.returncode, 1, proc.stderr)
                self.assertIn("guarded rust test file deleted", proc.stderr)


if __name__ == "__main__":
    unittest.main()
