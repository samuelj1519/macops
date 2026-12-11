English | [简体中文](../zh-CN/design/native-first-rebuild.md)

# mo Product Specification

`mo` is a unified native-tool front end for personal macOS environments: one table answers "what do I have, where is it, and who manages it?", one command answers "if I change it, what is the native command and what scope does it affect?", hands the terminal to the native tool, and reads that same object back afterwards. The primary acceptance question is: "what happened to the exact item I selected, and was anything else affected?"

## Scope

| Entry | User Task | Native Sources |
| --- | --- | --- |
| `app` | Inspect installs, versions, and locations; install, upgrade, uninstall | Homebrew, npm, pnpm, mise |
| `agent` | Inspect terminal agent installs and configuration profiles | mise manages one install; Claude Code also has multiple config profiles |
| `skill`, `pack` | Inspect and manage individual skills and capability packs | `gh skill`, Vercel Skills CLI; default root is `.agents/skills` |
| `plugin`, `market` | Manage plugins and marketplaces for a selected agent | `claude plugin`, Codex plugin commands |
| `config` | List managed files and current diffs; view, edit, single-file apply, re-add local edits | chezmoi |
| `lang` | Inspect and persist UI display language (default `en`, supports `zh-CN`) | `~/.config/macops/config.toml` |
| `tldr` | Print offline usage for any command | Command tree definitions |

`cap skill`, `cap pack`, `agent plugin`, and `agent marketplace` are permanent aliases for the top-level entries above. Entries are only views; adapters are organized by native tool so the same underlying fact can appear in multiple entries. See [Interaction & CLI](interaction.md#shared-command-shape) for the shared command shape.

Recommendations do not live inside the CLI: the dedicated `skills/mo` Agent Skill proposes next steps from local read-only facts, and users run ordinary entries. Host skill invocation settings are shown read-only with their config file path; edits go through `mo config edit` (see [Host Skill Config Paths](skills-and-plugins.md#host-skill-config-paths)).

## Key User Tasks

| User Task | Observable Completion Criteria |
| --- | --- |
| Edit a managed config file | Diff is visible by target path; writes affect only the selected file, and canceling leaves the file untouched |
| Handle same-named software | Node in mise and Node in Homebrew appear side by side; removing a project request (`unuse`) and removing an installed version (`uninstall`) have distinct actions, impacts, and readbacks |
| Manage plugins inside one Claude profile | Config directories under the shared install are distinguishable; plugin marketplace, scope layer, and project scope are clear, and commands run only in the selected host context |
| Install one skill member from a source | Pack and member are distinguishable; preview shows exact destination and granularity; when single-member install is unsupported, falls back to pack-level selection |

When one source cannot be verified, reliable results from other sources still display normally while missing evidence retains diagnostics. Changes to default behavior, release scope, or data responsibility require product sign-off and must be verified against [Verification & Acceptance](../development/verification.md).

## Configuration

`config` is the desired-state entry for files already managed by `chezmoi`. It unifies listing, inspecting, editing, applying, and re-adding those files without trying to become an application-specific settings editor: mise remains TOML and Claude remains `settings.json`. Unmanaged files are not discovered here.

A configuration object key consists of `chezmoi`, the path relative to the target root, and the active `destDir`. By default the root equals `$HOME`, so paths like `~/.claude-kimi/settings.json` work directly. With a custom root, only targets inside that root are accepted, and detail/preview views display both the root and absolute path. `~` always expands to the user's home directory and must still fall inside `destDir`; paths outside the target root are rejected before invoking any targeted `chezmoi` command.

Primary configuration actions: list (with current diffs), `show`, `diff`, `edit`, single-file `apply`, `re-add`, `add`, and `forget`. Entries take home-relative target paths rather than forcing users to remember `dot_` or `private_` source names, while keeping native verb names visible on screen.

`apply` must specify a single file. `chezmoi` applies all targets when invoked without arguments; `mo` never exposes targetless, full-tree, root-directory, or directory `apply` in the UI, nor executes them in non-interactive mode. Full-tree apply is especially dangerous when source and local files already diverge.

Keep `chezmoi`'s default `file` mode, manage permissions with `private_` and `executable_`, and preserve existing templates. Tools like mise and Claude may atomically rewrite config files; after local edits, bring changes back with a separate `chezmoi re-add`. Claude global pinning is offered only when the active mise config file is managed and a targeted diff exits `0` with empty output; `re-add` is suggested only after pinning succeeds and leaves a re-addable diff.

Out of scope for `mo`: encryption and password-manager integration, `run_once` scripts, externals, automatic `git commit` or `push`, `init`, `doctor`, `chattr`, macOS system preferences and binary plists, and multi-machine templates. Committing and pushing the dotfiles repository is not a configuration action.

When AI models or agents maintain configuration, they must edit source files through `mo` or `chezmoi`, inspect diffs, and apply a single file — never edit live files directly in `$HOME` or run a full-tree apply when diffs already exist.

## Failure Handling

Once a native command has started, `mo` preserves its output and exit status verbatim. Refusals originated by `mo` (missing binary, targetless `apply`, unclear scope, ambiguous object) use `mo`'s own explanation and exit codes so they are clearly distinguished from native tool failures. `mo` does not offer "retry whole transaction".

After an interrupted execution, the next command operates normally on its own target; to check whether a prior operation finished, run a native status query. `mo` only cleans up its own temporary interactive state, never places locks around native commands, and never records in-flight operations.

`chezmoi` `apply`, `add`, `edit`, and `forget` acquire a write lock on the persistent state database (default `~/.config/chezmoi/chezmoistate.boltdb`) and report `timeout obtaining persistent state lock` on contention. `mo` does not add its own target file locks. See [chezmoi troubleshooting](https://www.chezmoi.io/user-guide/frequently-asked-questions/troubleshooting/#chezmoi-reports-chezmoi-timeout-or-chezmoi-timeout-obtaining-persistent-state-lock).

## Development Boundaries

- Never build an install database or manifest, never copy native payloads, never directly rewrite native configs, and never read or write the legacy `~/.local/state/macops` directory. State comes solely from native readback.
- Terminal agents are installed once through mise; Claude Code is maintained as "one installation + multiple config profiles" (see [Claude Code Instances](claude-code-instances.md)).
- When a native tool lacks a capability, the UI exposes only what it actually supports (for example, viewing config or opening the `chezmoi` editor).
- Before implementing any action, verify the native command's arguments, scope, and behavior locally; record version-specific facts in [Native Tools Reference](../development/native-tools.md).
- Keep codebase size within the anti-bloat budget in the [Implementation Plan](../development/native-first-rebuild-plan.md).

[Interaction & CLI](interaction.md) · [Terminal UI](terminal-ui.md) · [Architecture](architecture.md) · [Skills & Plugins](skills-and-plugins.md) · [Implementation Plan](../development/native-first-rebuild-plan.md)
