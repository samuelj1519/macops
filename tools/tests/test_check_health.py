import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check_health import check_repo


def _make_minimal_repo(root: Path, src_body: str = 'pub fn hi() -> &\'static str { "app.ok" }\n') -> None:
    (root / "Cargo.toml").write_text(
        '[workspace]\nmembers = ["crates/app"]\n',
        encoding="utf-8",
    )
    app_dir = root / "crates" / "app"
    (app_dir / "src").mkdir(parents=True)
    (app_dir / "locales").mkdir(parents=True)
    (app_dir / "Cargo.toml").write_text(
        '[package]\nname = "macops"\n\n[lints]\nworkspace = true\n',
        encoding="utf-8",
    )
    (app_dir / "src" / "lib.rs").write_text(src_body, encoding="utf-8")
    (app_dir / "locales" / "en.toml").write_text('[app]\nok = "ok"\n', encoding="utf-8")
    (app_dir / "locales" / "zh-CN.toml").write_text('[app]\nok = "正常"\n', encoding="utf-8")


class CheckHealthTests(unittest.TestCase):
    def test_clean_minimal_repo_passes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _make_minimal_repo(root)
            failures, stats = check_repo(root)
            self.assertEqual(failures, [])
            self.assertEqual(stats["file_count"], 1)
            self.assertEqual(stats["locale_keys"], 1)

    def test_build_script_obeys_production_boundaries(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _make_minimal_repo(root)
            (root / "crates/app/build.rs").write_text('fn main() { let _ = "MO_FAKE"; }\n', encoding="utf-8")
            failures, stats = check_repo(root)
            self.assertEqual(stats["file_count"], 2)
            self.assertIn("build.rs:1: forbidden production test hook `MO_FAKE`", "\n".join(failures))

    def test_long_sources_are_checked_to_the_end(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            body = "\n" * 15_000 + 'const OK: &str = "app.ok";\n'
            _make_minimal_repo(root, src_body=body)
            self.assertEqual(check_repo(root)[0], [])
            (root / "crates/app/src/lib.rs").write_text(body + "unsafe fn nope() {}", encoding="utf-8")
            self.assertEqual(check_repo(root)[0], ["crates/app/src/lib.rs:15002: forbidden `unsafe`"])

    def test_rejects_forbidden_boundaries_and_mo_test_hooks(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bad_src = "\n".join([
                'const OK: &str = "app.ok";',
                'const LANG: &str = "MO_LANG";',
                'const HOOK: &str = "MO_FAKE_TEST_HOOK";',
                'const LEGACY: &str = "~/.local/state/macops";',
                'const CURSOR: &str = "~/.cursor";',
                'const WRAP: &str = "sandbox-exec";',
                'unsafe fn nope() {}',
            ])
            _make_minimal_repo(root, src_body=bad_src)
            failures, _ = check_repo(root)
            joined = "\n".join(failures)
            self.assertNotIn("MO_LANG", joined)
            self.assertIn("MO_FAKE_TEST_HOOK", joined)
            self.assertIn("forbidden legacy state or cursor path", joined)
            self.assertIn("forbidden dependency or wrapper", joined)
            self.assertIn("forbidden `unsafe`", joined)

    def test_rejects_locale_divergence_and_unused_keys(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _make_minimal_repo(root)
            (root / "crates/app/locales/en.toml").write_text(
                '[app]\nok = "ok"\ndead = "unused"\n',
                encoding="utf-8",
            )
            failures, _ = check_repo(root)
            joined = "\n".join(failures)
            self.assertIn("key sets diverge", joined)
            self.assertIn("1 unused keys", joined)

    def test_rejects_missing_workspace_lint_inheritance(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _make_minimal_repo(root)
            (root / "crates/app/Cargo.toml").write_text(
                '[package]\nname = "macops"\n',
                encoding="utf-8",
            )
            failures, _ = check_repo(root)
            self.assertIn("missing `[lints] workspace = true`", "\n".join(failures))

    def test_rejects_empty_workspace_members_and_supports_globs(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _make_minimal_repo(root)
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            failures, _ = check_repo(root)
            self.assertIn("missing or empty `[workspace] members`", "\n".join(failures))

            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n', encoding="utf-8")
            failures_glob, _ = check_repo(root)
            self.assertEqual(failures_glob, [])


if __name__ == "__main__":
    unittest.main()
