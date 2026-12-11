import json
import os
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path


home = Path(os.environ["HOME"])
prefix = Path(sys.argv[2])
assert sys.argv[1] == "--prefix"
assert prefix.is_dir() and not any(prefix.iterdir())
assert sys.argv[3:7] == ["--package=skills@1.10.1", "--", "/usr/bin/env", "-C"]
assert Path(sys.argv[7]).is_dir() and Path(sys.argv[7]) != Path.cwd()
assert sys.argv[8] == "skills"
verb, *arguments = sys.argv[9:]
assert "--global" in arguments
assert "--all" not in arguments and "--yes" not in arguments and "-y" not in arguments
agent_option = arguments.index("--agent")
agent = arguments[agent_option + 1]
root = {
    "continue": home / ".continue",
    "windsurf": home / ".codeium/windsurf",
    "antigravity-cli": home / ".gemini/config",
}.get(agent)
if agent == "claude-code":
    root = Path(os.environ["CLAUDE_CONFIG_DIR"])
assert root is not None and home in root.parents and root.is_dir()
state = Path(os.environ["XDG_STATE_HOME"])
assert state == root / ".local/state"
with (home / "native.log").open("a") as log:
    print("\t".join([str(root), str(state), verb, *arguments]), file=log)

mode = (home / "mode").read_text().strip() if (home / "mode").is_file() else ""
if mode == "fail":
    print("fixture native error", file=sys.stderr)
    sys.exit(23)
if mode == "cancel":
    if sys.stdin.isatty():
        print("Native fixture confirmation [y/N]", flush=True)
        assert input().strip() == "n"
    sys.exit(0)

lock = state / "skills/.skill-lock.json"
entries = json.loads(lock.read_text())["skills"] if lock.is_file() else {}
skills = root / "skills"

if verb == "add":
    source = arguments[0]
    assert arguments[arguments.index("--skill") + 1] == "*" and "--copy" in arguments
    changes = {"demo": "new", "fresh": "added"} if mode == "refresh" else {
        "demo": "original", "retired": "still present"
    }
    for name, value in changes.items():
        member = skills / name
        member.mkdir(exist_ok=True, parents=True)
        (member / "SKILL.md").write_text(f"---\nname: {name}\n---\n{value}\n")
        entries[name] = {
            "source": source,
            "sourceUrl": source,
            "installMode": "copy",
            "updatedAt": datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
        }
elif verb == "remove":
    assert mode not in {"refresh", "partial"}
    names = []
    for name in arguments:
        if name.startswith("-"):
            break
        names.append(name)
    assert names and all(name in entries for name in names)
    if mode == "retain":
        print("native successful exit without removal")
        sys.exit(0)
    for name in names:
        shutil.rmtree(skills / name)
        # Model the pinned native command's possible canonical cleanup.
        canonical = home / ".agents/skills" / name
        if canonical.is_symlink():
            canonical.unlink()
        elif canonical.is_dir():
            shutil.rmtree(canonical)
        if mode != "retain-record":
            del entries[name]
else:
    sys.exit(19)

lock.parent.mkdir(exist_ok=True, parents=True)
lock.write_text(json.dumps({"version": 3, "skills": entries}))
print("native fixture completed")
