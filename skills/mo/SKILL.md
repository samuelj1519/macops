---
name: mo
description: Use macops mo to inspect local macOS apps, Node requests, terminal agents, Codex plugins and marketplaces, skills, packs, or chezmoi configuration, recommend the next native action from local evidence, and verify its result.
---

# mo

1. Locate the object. Start with `mo --help` and the chosen entry's `--help`, then use a list or a precise query to read the manager, native identifier and scope. Keep the user's requested scope even when several managers share the name. Add `--json` when the installed `mo` supports it and you need to parse the result.
2. Recommend from evidence. Base each proposal on facts you just read: the exact configuration path, the installed versions, the managed state. A recommendation names the ordinary `mo` command and its native equivalent; it is a proposal until the user authorizes the write.
3. Preview, then write. Run the ordinary command with `--preview` to refresh the target and show the native command and scope. After authorization, run the same command without `--preview`.
4. Verify. Read the native exit status and the readback of the same object. When the effect is unknown, query the same target before choosing any further write.

Read [commands](references/commands.md) for entry points, common recommendations and exit codes. A missing source, failed query or ambiguous list is a reason to investigate before choosing a write.
