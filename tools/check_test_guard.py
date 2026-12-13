#!/usr/bin/env python3
"""Guard Rust and Python test suites against silent test or assertion weakening."""
import argparse
import io
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import tokenize

RUST_TEST_ATTR = re.compile(r"^\s*#\[(?:core::prelude::v1::)?test\]")
RUST_CFG_TEST = re.compile(r"#\[\s*cfg\s*\(\s*test\s*\)\s*\]")
RUST_ASSERT = re.compile(r"\b(?:(?:debug_)?assert(?:_eq|_ne)?!|check_prop\s*\()")
RUST_SKIP = re.compile(
    r"^\s*(?:#\[\s*ignore\s*\]|#\[\s*ignore\s*=(?!\s*\"native\"\s*\])|#\[\s*cfg\s*\(\s*(?:any\(\s*\)|false)\s*\)\s*\]|//\s*#\[test\])"
)

PY_TEST_DEF = re.compile(r"^\s*def\s+test_[A-Za-z0-9_]*\s*\(")
PY_ASSERT = re.compile(r"\bself\.assert[A-Za-z0-9_]*\s*\(|^\s*assert\b")
PY_SKIP = re.compile(
    r"^\s*@\s*(?:[A-Za-z_][A-Za-z0-9_]*\.)?(?:skip|skipIf|skipUnless|expectedFailure)\b|^\s*self\.skipTest\s*\("
)


def is_guarded_test_path(rel_path: str) -> str | None:
    """Return 'rust' or 'python' if rel_path is a guarded test file, else None."""
    path = PurePosixPath(rel_path)
    parts = path.parts
    if path.suffix == ".rs":
        if len(parts) >= 3 and parts[0] == "crates" and "tests" in parts[2:]:
            return "rust"
        if len(parts) >= 4 and parts[0] == "crates" and parts[2] == "src":
            if path.name == "tests.rs" or path.name.endswith("_tests.rs"):
                return "rust"
    if path.suffix == ".py" and len(parts) >= 3 and parts[:2] == ("tools", "tests"):
        if path.name.startswith("test_"):
            return "python"
    return None


def is_rust_prod_path(rel_path: str) -> bool:
    path = PurePosixPath(rel_path)
    parts = path.parts
    return (
        path.suffix == ".rs"
        and len(parts) >= 4
        and parts[0] == "crates"
        and parts[2] == "src"
        and is_guarded_test_path(rel_path) is None
    )


def strip_rust_comments(text: str) -> str:
    """Strip Rust // and nested /* ... */ comments while preserving string literals and newlines."""
    out: list[str] = []
    i = 0
    n = len(text)
    block_depth = 0
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if block_depth > 0:
            if ch == "/" and nxt == "*":
                block_depth += 1
                i += 2
            elif ch == "*" and nxt == "/":
                block_depth -= 1
                i += 2
            elif ch == "\n":
                out.append("\n")
                i += 1
            else:
                i += 1
            continue
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and text[i] != "\n":
                i += 1
            continue
        if ch == "/" and nxt == "*":
            block_depth = 1
            i += 2
            continue
        if ch == '"':
            out.append(ch)
            i += 1
            while i < n:
                c = text[i]
                out.append(c)
                i += 1
                if c == "\\" and i < n:
                    out.append(text[i])
                    i += 1
                elif c == '"':
                    break
            continue
        if ch == "r" and (nxt == "#" or nxt == '"'):
            j = i + 1
            while j < n and text[j] == "#":
                j += 1
            if j < n and text[j] == '"':
                hashes = j - (i + 1)
                closing = '"' + ("#" * hashes)
                end = text.find(closing, j + 1)
                if end == -1:
                    out.append(text[i:])
                    break
                out.append(text[i : end + len(closing)])
                i = end + len(closing)
                continue
        out.append(ch)
        i += 1
    return "".join(out)


def strip_python_comments(text: str) -> str:
    """Remove Python # comment tokens while preserving code structure and line positions."""
    try:
        tokens = tokenize.generate_tokens(io.StringIO(text).readline)
        lines = text.splitlines(keepends=True)
        spans: dict[int, list[tuple[int, int]]] = {}
        for tok in tokens:
            if tok.type == tokenize.COMMENT:
                lineno = tok.start[0] - 1
                spans.setdefault(lineno, []).append((tok.start[1], tok.end[1]))
        cleaned: list[str] = []
        for idx, line in enumerate(lines):
            if idx not in spans:
                cleaned.append(line)
                continue
            buf = list(line)
            for start_col, end_col in spans[idx]:
                for pos in range(start_col, min(end_col, len(buf))):
                    buf[pos] = " "
            cleaned.append("".join(buf))
        return "".join(cleaned)
    except tokenize.TokenError:
        return "\n".join(line.split("#", 1)[0] for line in text.splitlines())


def count_metrics(kind: str, text: str) -> tuple[int, int]:
    """Return (test_count, assertion_count) for a Rust or Python test source (comments stripped)."""
    if kind == "rust":
        code = strip_rust_comments(text)
        tests = sum(1 for line in code.splitlines() if RUST_TEST_ATTR.search(line))
        asserts = len(RUST_ASSERT.findall(code))
        return tests, asserts
    code = strip_python_comments(text)
    tests = sum(1 for line in code.splitlines() if PY_TEST_DEF.search(line))
    asserts = sum(len(PY_ASSERT.findall(line)) for line in code.splitlines())
    return tests, asserts


def added_skip_lines(kind: str, unified_diff: str) -> list[str]:
    pattern = RUST_SKIP if kind == "rust" else PY_SKIP
    hits: list[str] = []
    for line in unified_diff.splitlines():
        if not line.startswith("+") or line.startswith("+++"):
            continue
        body = line[1:]
        if pattern.search(body):
            hits.append(body.strip())
    return hits


def parse_allowlist(text: str) -> set[str]:
    allowed: set[str] = set()
    for raw in text.splitlines():
        entry = raw.split("#", 1)[0].strip()
        if entry:
            allowed.add(entry)
    return allowed


def load_allowlist(path: Path | None) -> set[str]:
    if path is None or not path.is_file():
        return set()
    return parse_allowlist(path.read_text(encoding="utf-8"))


def load_trusted_allowlist(root: Path, base_rev: str, allow_file: Path | None) -> set[str]:
    """Load allowlist from the trusted base revision when inside the repo.

    Candidate-only edits to `.devnorm/test-guard-allow.txt` cannot self-approve
    test deletions or weakenings.
    """
    if allow_file is None:
        return set()
    resolved_root = root.resolve()
    resolved_allow = allow_file.resolve()
    try:
        rel = resolved_allow.relative_to(resolved_root).as_posix()
    except ValueError:
        return load_allowlist(allow_file)
    return parse_allowlist(_git_show(root, base_rev, rel))


def _git(root: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-c", "core.quotePath=false", *args],
        cwd=root,
        capture_output=True,
        text=True,
        check=check,
    )


def _git_show(root: Path, rev: str, rel_path: str) -> str:
    proc = _git(root, "show", f"{rev}:{rel_path}", check=False)
    return proc.stdout if proc.returncode == 0 else ""


def _read_new(root: Path, new_rev: str | None, rel_path: str) -> str:
    if new_rev is None:
        new_path = root / rel_path
        return new_path.read_text(encoding="utf-8") if new_path.is_file() else ""
    return _git_show(root, new_rev, rel_path)


def check_diff(
    root: Path,
    *,
    base: str | None = None,
    head: str | None = None,
    staged: bool = False,
    allow_file: Path | None = None,
) -> tuple[list[str], int]:
    if staged:
        diff_args = ["diff", "--cached", "--no-renames"]
        old_rev = "HEAD"
        new_rev: str | None = ""
    else:
        if not base:
            raise ValueError("either --base or --staged is required")
        diff_args = ["diff", "--no-renames", f"{base}..{head}" if head else base]
        old_rev = base
        new_rev = head

    allowed = load_trusted_allowlist(root, old_rev, allow_file)

    status_out = _git(root, *diff_args, "--name-status").stdout
    violations: list[str] = []
    checked = 0

    for line in status_out.splitlines():
        if not line.strip():
            continue
        status_raw, rel_path = line.split("\t", 1)
        status = status_raw[0]
        if rel_path in allowed:
            continue

        kind = is_guarded_test_path(rel_path)
        if kind is None:
            if status != "A" and is_rust_prod_path(rel_path):
                old_cfg = len(RUST_CFG_TEST.findall(strip_rust_comments(_git_show(root, old_rev, rel_path))))
                new_cfg = len(RUST_CFG_TEST.findall(strip_rust_comments(_read_new(root, new_rev, rel_path))))
                if new_cfg < old_cfg:
                    violations.append(
                        f"{rel_path}: #[cfg(test)] wiring count decreased ({old_cfg} -> {new_cfg})"
                    )
            continue

        checked += 1
        if status == "D":
            violations.append(f"{rel_path}: guarded {kind} test file deleted")
            continue

        patch = _git(root, *diff_args, "-U0", "--", rel_path).stdout
        for skip_line in added_skip_lines(kind, patch):
            violations.append(f"{rel_path}: added test skip/disable directive `{skip_line}`")

        if status == "A":
            continue

        old_text = _git_show(root, old_rev, rel_path)
        new_text = _read_new(root, new_rev, rel_path)
        old_tests, old_asserts = count_metrics(kind, old_text)
        new_tests, new_asserts = count_metrics(kind, new_text)
        if new_tests < old_tests:
            violations.append(
                f"{rel_path}: test count decreased ({old_tests} -> {new_tests})"
            )
        if new_asserts < old_asserts:
            violations.append(
                f"{rel_path}: assertion count decreased ({old_asserts} -> {new_asserts})"
            )

    return violations, checked


def ci_ranges(root: Path, before: str | None, pr_base: str | None) -> list[tuple[str, str]]:
    """Use the event's exact base. A newly created main has no previous tip."""
    if before == "0" * 40:
        if _git(root, "rev-parse", "--is-shallow-repository").stdout.strip() != "false":
            raise ValueError("full history unavailable for initial push")
        history = _git(root, "rev-list", "--first-parent", "--reverse", "HEAD").stdout.splitlines()
        print(f"test-guard: initial snapshot {history[0]}, {len(history) - 1} transitions")
        return list(zip(history, history[1:]))
    base = pr_base if before is None else before
    if not base or not re.fullmatch(r"[0-9a-f]{40}", base) or _git(
        root, "cat-file", "-e", f"{base}^{{commit}}", check=False
    ).returncode:
        raise ValueError(f"event base unavailable: {base!r}")
    return [(base, "HEAD")]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--base", help="Base git ref/commit to compare against")
    mode.add_argument("--staged", action="store_true", help="Check staged changes against HEAD")
    mode.add_argument("--push-before", help="Previous main SHA from the push event")
    mode.add_argument("--pr-base", help="Base SHA from the pull request event")
    parser.add_argument("--head", help="Optional head git ref/commit (valid with --base)")
    parser.add_argument("--allow-file", type=Path, help="Optional newline-separated allowlist path")
    args = parser.parse_args(argv)
    if args.head and not args.base:
        parser.error("--head requires --base")

    root = Path(_git(Path.cwd(), "rev-parse", "--show-toplevel").stdout.strip())
    allow_file = args.allow_file
    if allow_file is None:
        allow_file = root / ".devnorm" / "test-guard-allow.txt"

    ranges = [(args.base, args.head)]
    if args.push_before is not None or args.pr_base is not None:
        try:
            ranges = ci_ranges(root, args.push_before, args.pr_base)
        except ValueError as exc:
            print(f"test-guard: {exc}", file=sys.stderr)
            return 1
    checked = 0
    failed = False
    for base, head in ranges:
        violations, count = check_diff(
            root, base=base, head=head, staged=args.staged, allow_file=allow_file,
        )
        checked += count
        for item in violations:
            print(f"{base or 'HEAD'}..{head or 'local'}: {item}", file=sys.stderr)
            failed = True
    if failed:
        return 1

    print(f"test-guard ok: {checked} guarded test file(s) checked, 0 violations")
    return 0


if __name__ == "__main__":
    sys.exit(main())
