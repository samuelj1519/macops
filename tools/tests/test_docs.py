import re
import unittest
from pathlib import Path
from urllib.parse import unquote


ROOT = Path(__file__).resolve().parents[2]
EXCLUDED_PARTS = {"target", ".worktrees", "artifacts"}
SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
FENCE_RE = re.compile(r"^\s*(`{3,}|~{3,})")


def iter_markdown_files(root: Path = ROOT) -> list[Path]:
    files: list[Path] = []
    for path in sorted(root.glob("*.md")):
        if path.is_file():
            files.append(path)
    for subdir in ("docs", "skills"):
        base = root / subdir
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*.md")):
            rel_parts = path.relative_to(root).parts
            if any(part in EXCLUDED_PARTS for part in rel_parts):
                continue
            if path.is_file():
                files.append(path)
    return files


def _skip_inline_code(line: str, pos: int) -> int:
    end = pos
    while end < len(line) and line[end] == "`":
        end += 1
    ticks = line[pos:end]
    closing = line.find(ticks, end)
    return closing + len(ticks) if closing != -1 else end


def extract_link_targets(text: str) -> list[tuple[int, str]]:
    """Extract Markdown inline link targets outside fenced and inline code."""
    results: list[tuple[int, str]] = []
    fence_char = ""
    fence_len = 0

    for lineno, line in enumerate(text.splitlines(), 1):
        match = FENCE_RE.match(line)
        if match:
            marker = match.group(1)
            if not fence_char:
                fence_char = marker[0]
                fence_len = len(marker)
                continue
            if marker[0] == fence_char and len(marker) >= fence_len and line[match.end():].strip() == "":
                fence_char = ""
                fence_len = 0
                continue
        if fence_char:
            continue

        i = 0
        n = len(line)
        while i < n:
            ch = line[i]
            if ch == "\\":
                i += 2
                continue
            if ch == "`":
                i = _skip_inline_code(line, i)
                continue
            if ch == "[":
                j = i + 1
                depth = 1
                while j < n and depth > 0:
                    if line[j] == "\\":
                        j += 2
                        continue
                    if line[j] == "`":
                        j = _skip_inline_code(line, j)
                        continue
                    if line[j] == "[":
                        depth += 1
                    elif line[j] == "]":
                        depth -= 1
                    j += 1
                if depth == 0 and j < n and line[j] == "(":
                    k = j + 1
                    paren_depth = 1
                    while k < n and paren_depth > 0:
                        if line[k] == "\\":
                            k += 2
                            continue
                        if line[k] == "(":
                            paren_depth += 1
                        elif line[k] == ")":
                            paren_depth -= 1
                        k += 1
                    if paren_depth == 0:
                        raw = line[j + 1 : k - 1].strip()
                        if raw:
                            results.append((lineno, raw))
                        i = k
                        continue
            i += 1
    return results


def parse_relative_target(raw: str) -> str | None:
    if raw.startswith("<"):
        end = raw.find(">")
        target = raw[1:end].strip() if end != -1 else raw[1:].strip()
    else:
        target = raw.split()[0]
    if not target or target.startswith("#") or SCHEME_RE.match(target):
        return None
    path_part = target.split("#", 1)[0].split("?", 1)[0]
    if not path_part:
        return None
    return unquote(path_part)


class DocsTests(unittest.TestCase):
    def test_all_relative_markdown_links_resolve(self):
        broken: list[str] = []
        for md in iter_markdown_files():
            text = md.read_text(encoding="utf-8")
            for lineno, raw in extract_link_targets(text):
                rel_target = parse_relative_target(raw)
                if rel_target is None:
                    continue
                resolved = (md.parent / rel_target).resolve()
                if not resolved.exists():
                    rel_md = md.relative_to(ROOT)
                    broken.append(f"{rel_md}:{lineno}: broken link `{raw}`")
        self.assertEqual(broken, [], "\n".join(broken))

    def test_readme_bilingual_pair_exists(self):
        self.assertTrue((ROOT / "README.md").is_file(), "README.md must exist")
        self.assertTrue((ROOT / "README.zh-CN.md").is_file(), "README.zh-CN.md must exist")

    def test_bilingual_docs_mirrors_match(self):
        docs_root = ROOT / "docs"
        zh_root = docs_root / "zh-CN"
        en_dirs = (
            Path("."),
            Path("design"),
            Path("development"),
        )
        en_files: set[Path] = set()
        for rel_dir in en_dirs:
            directory = docs_root / rel_dir
            if not directory.is_dir():
                continue
            for path in directory.iterdir():
                if path.is_file() and path.suffix == ".md":
                    en_files.add((rel_dir / path.name) if rel_dir != Path(".") else Path(path.name))

        zh_files: set[Path] = set()
        if zh_root.is_dir():
            for path in zh_root.rglob("*.md"):
                if path.is_file():
                    zh_files.add(path.relative_to(zh_root))

        missing_in_zh = sorted(str(p) for p in en_files - zh_files)
        extra_in_zh = sorted(str(p) for p in zh_files - en_files)
        self.assertEqual(missing_in_zh, [], f"Missing under docs/zh-CN/: {missing_in_zh}")
        self.assertEqual(extra_in_zh, [], f"Extra under docs/zh-CN/ without EN source: {extra_in_zh}")


if __name__ == "__main__":
    unittest.main()
