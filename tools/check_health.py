#!/usr/bin/env python3
"""Architecture health check: boundaries, anti-bloat LOC budgets, and locale hygiene."""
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


def main():
    root = Path(__file__).resolve().parent.parent
    src_root = root / "crates" / "app" / "src"
    prod_files = [
        p for p in sorted(src_root.rglob("*.rs"))
        if p.name != "tests.rs" and not p.name.endswith("_tests.rs")
    ]

    failures = []
    total_loc = 0
    all_src_parts = []

    for path in prod_files:
        text = path.read_text(encoding="utf-8")
        all_src_parts.append(text)
        lines = text.splitlines()
        rel = path.relative_to(root)
        total_loc += len(lines)
        if len(lines) > MAX_FILE_LOC:
            failures.append(f"{rel}: {len(lines)} lines exceeds single-file cap ({MAX_FILE_LOC})")

        for idx, line in enumerate(lines, 1):
            if re.search(r"\bunsafe\b", line):
                failures.append(f"{rel}:{idx}: forbidden `unsafe`")
            if re.search(r"\bratatu[i]\b|\bsandbox-exec\b", line):
                failures.append(f"{rel}:{idx}: forbidden dependency or wrapper")
            if ".local/state/macops" in line or ".cursor" in line:
                failures.append(f"{rel}:{idx}: forbidden legacy state or cursor path")
            for m in re.finditer(r"\b(MO_[A-Z0-9_]+)\b", line):
                if m.group(1) not in ALLOWED_MO_ENVS:
                    failures.append(f"{rel}:{idx}: forbidden production test hook `{m.group(1)}`")

    if total_loc > MAX_PROD_LOC:
        failures.append(f"crates/app/src: total {total_loc} lines exceeds budget ({MAX_PROD_LOC})")

    all_src = "\n".join(all_src_parts)
    en_flat = flatten(tomllib.loads((root / "crates/app/locales/en.toml").read_text(encoding="utf-8")))
    zh_flat = flatten(tomllib.loads((root / "crates/app/locales/zh-CN.toml").read_text(encoding="utf-8")))
    if set(en_flat) != set(zh_flat):
        failures.append("crates/app/locales: en.toml and zh-CN.toml key sets diverge")

    unused = [
        k for k in sorted(en_flat)
        if not k.startswith(("cli.cmd.", "cli.arg.", "cli.val.", "clap."))
        and f'"{k}"' not in all_src
    ]
    if unused:
        failures.append(f"crates/app/locales/en.toml: {len(unused)} unused keys (first 5: {unused[:5]})")

    if failures:
        for item in failures:
            print(item, file=sys.stderr)
        return 1

    print(
        f"health ok: {total_loc}/{MAX_PROD_LOC} prod LOC across {len(prod_files)} files "
        f"(max file <= {MAX_FILE_LOC}), {len(en_flat)} active locale keys, 0 boundary violations"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
