#!/usr/bin/env python3
"""Architecture health check: boundaries, LOC budgets, lint inheritance, and locale hygiene."""
from pathlib import Path
import re
import sys
import tomllib

MAX_PROD_LOC = 13_000
MAX_FILE_LOC = 600
ALLOWED_MO_ENVS = {"MO_LANG"}


def flatten(table, prefix=""):
    out = {}
    for key, val in table.items():
        full = f"{prefix}.{key}" if prefix else key
        if isinstance(val, dict):
            out.update(flatten(val, full))
        else:
            out[full] = val
    return out


def check_workspace_lints(root: Path) -> list[str]:
    root_manifest = root / "Cargo.toml"
    if not root_manifest.is_file():
        return ["Cargo.toml: missing root workspace manifest"]
    workspace = tomllib.loads(root_manifest.read_text(encoding="utf-8")).get("workspace", {})
    members = workspace.get("members", [])
    if not members:
        return ["Cargo.toml: missing or empty `[workspace] members`"]
    failures: list[str] = []
    for member in members:
        matched_dirs = sorted(p for p in root.glob(member) if p.is_dir()) if any(c in member for c in "*?[") else [root / member]
        if not matched_dirs:
            failures.append(f"{member}: workspace member pattern matched no directories")
            continue
        for member_dir in matched_dirs:
            rel_member = member_dir.relative_to(root).as_posix()
            manifest_path = member_dir / "Cargo.toml"
            if not manifest_path.is_file():
                failures.append(f"{rel_member}/Cargo.toml: missing workspace member manifest")
                continue
            manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
            if manifest.get("lints", {}).get("workspace") is not True:
                failures.append(f"{rel_member}/Cargo.toml: missing `[lints] workspace = true`")
    return failures


def check_repo(
    root: Path,
    *,
    max_prod_loc: int = MAX_PROD_LOC,
    max_file_loc: int = MAX_FILE_LOC,
) -> tuple[list[str], dict[str, int]]:
    src_root = root / "crates" / "app" / "src"
    prod_files = [
        p for p in sorted(src_root.rglob("*.rs"))
        if p.name != "tests.rs" and not p.name.endswith("_tests.rs")
    ]

    prod_files.extend(src_root.parent.glob("build.rs"))
    failures = check_workspace_lints(root)
    total_loc = 0
    all_src_parts: list[str] = []

    for path in prod_files:
        text = path.read_text(encoding="utf-8")
        all_src_parts.append(text)
        lines = text.splitlines()
        rel = path.relative_to(root).as_posix()
        total_loc += len(lines)
        if len(lines) > max_file_loc:
            failures.append(f"{rel}: {len(lines)} lines exceeds single-file cap ({max_file_loc})")

        for idx, line in enumerate(lines, 1):
            if re.search(r"\bunsafe\b", line):
                failures.append(f"{rel}:{idx}: forbidden `unsafe`")
            if re.search(r"\bratatu[i]\b|\bsandbox-exec\b", line):
                failures.append(f"{rel}:{idx}: forbidden dependency or wrapper")
            if ".local/state/macops" in line or ".cursor" in line:
                failures.append(f"{rel}:{idx}: forbidden legacy state or cursor path")
            for match in re.finditer(r"\b(MO_[A-Z0-9_]+)\b", line):
                if match.group(1) not in ALLOWED_MO_ENVS:
                    failures.append(
                        f"{rel}:{idx}: forbidden production test hook `{match.group(1)}`"
                    )

    if total_loc > max_prod_loc:
        failures.append(f"crates/app: total {total_loc} lines exceeds budget ({max_prod_loc})")

    all_src = "\n".join(all_src_parts)
    en_flat = flatten(tomllib.loads((root / "crates/app/locales/en.toml").read_text(encoding="utf-8")))
    zh_flat = flatten(tomllib.loads((root / "crates/app/locales/zh-CN.toml").read_text(encoding="utf-8")))
    if set(en_flat) != set(zh_flat):
        failures.append("crates/app/locales: en.toml and zh-CN.toml key sets diverge")

    unused = [
        key for key in sorted(en_flat)
        if not key.startswith(("cli.cmd.", "cli.arg.", "cli.val.", "clap."))
        and f'"{key}"' not in all_src
    ]
    if unused:
        failures.append(f"crates/app/locales/en.toml: {len(unused)} unused keys (first 5: {unused[:5]})")

    stats = {
        "total_loc": total_loc,
        "max_prod_loc": max_prod_loc,
        "file_count": len(prod_files),
        "max_file_loc": max_file_loc,
        "locale_keys": len(en_flat),
    }
    return failures, stats


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    failures, stats = check_repo(root)
    if failures:
        for item in failures:
            print(item, file=sys.stderr)
        return 1

    print(
        f"health ok: {stats['total_loc']}/{stats['max_prod_loc']} prod LOC across "
        f"{stats['file_count']} files (max file <= {stats['max_file_loc']}), "
        f"{stats['locale_keys']} active locale keys, 0 boundary violations"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
