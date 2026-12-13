English | [简体中文](../zh-CN/design/native-first-rebuild.md)

# mo Product Specification

`mo` is a unified native-tool front end for personal macOS environments: one table answers "what do I have, where is it, and who manages it?", one command answers "if I change it, what is the native command and what scope does it affect?", hands the terminal to the native tool, and reads that same object back afterwards. The primary acceptance question is: "what happened to the exact item I selected, and was anything else affected?"

## Scope

| Entry | User Task | Native Sources |
| --- | --- | --- |
| `app` | Inspect installs, versions, and locations; install, upgrade, uninstall | Homebrew, npm, pnpm, mise |
| `agent` | Identify launchers and versions, maintain supported built-ins | mise, `PATH` and read-only registration |
| `skill`, `pack` | Inspect and manage individual skills (with mode & symlink doctor) and capability packs | `gh skill`, Vercel Skills CLI; default root is `.agents/skills` |
| `plugin`, `market` | Manage Codex plugins and marketplaces | `codex plugin` and `~/.codex/config.toml` |
| `config` | List managed files and current diffs; view, edit, single-file apply, re-add local edits | chezmoi |
| `lang` | Inspect and persist UI display language (default `en`, supports `zh-CN`) | `~/.config/macops/config.toml` |

The seven domains (`app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`) plus `lang` form the single flat command surface. Entries are views over shared native adapters so the same underlying fact can appear in multiple entries. See [Interaction & CLI](interaction.md#shared-command-shape) for the shared command shape.

Recommendations do not live inside the CLI: the dedicated `skills/mo` Agent Skill proposes next steps from local read-only facts, and users run ordinary entries. Host skill invocation settings are shown read-only with their config file path; edits go through `mo config edit` (see [Host Skill Config Paths](skills-and-plugins.md#host-skill-config-paths)).

## Key User Tasks

| User Task | Observable Completion Criteria |
| --- | --- |
| Edit a managed config file | Diff is visible by target path; writes affect only the selected file, and canceling before handoff leaves the file untouched |
| Handle same-named software | Node in mise and Node in Homebrew appear side by side; removing a project request (`unuse`) and removing an installed version (`uninstall`) have distinct actions, impacts, and readbacks |
| Manage a Codex plugin | Preview identifies the Codex home, plugin ID, marketplace and source. The same selection is verified after the write. |
| Install selected skills | Preview the source, members and known destination or explain who chooses it. Never expand a subset to a pack. Verify the selection within the actual root. |

When one source cannot be verified, reliable results from other sources still display normally while missing evidence retains diagnostics. Changes to default behavior, release scope, or data responsibility require product sign-off and must be verified against [Verification & Acceptance](../development/verification.md).

## What counts as success

**Design target for the next implementation, based on `dbf8597`.** The [implementation plan](../development/native-first-rebuild-plan.md) separates outstanding differences from accepted behavior. Start with a user in a repository selecting `alpha` and `beta` from one source. A user-level copy of `alpha` cannot make a project install of just `beta` complete. Adding another entry for the same installed application must likewise leave one selectable installation.

| Decision the user needs | Required evidence | If the evidence is missing |
| --- | --- | --- |
| Can I act on this item? | A valid target for the verb and its actual native scope. First installs use an explicit package spec and a destination. | Show verified facts, explain limitations, give a precise retry when possible. Never silently switch manager, version or root. |
| What will the command affect? | A preview of the arguments and scope, including any group effect or choice left to the native tool. | Stop an implicit scope decision if project membership cannot be established. A known non-project directory permits the documented user default. |
| Did it work? | Native status plus the [required facts for this action](skills-and-plugins.md). Check explicitly selected members at their actual destination. | Report observations by root. If required evidence is still missing after one read-only retry, preserve a native failure or exit `5` on native success. |
| Can I try again? | Re-query the original target and distinguish unchanged, partial, unknown and confirmed effects. | Retain diagnostics. A new write requires a new explicit action. |

A tool may choose **members** independently of **scope**. Native selection limits the claims we can make. The preview says which choices are open. The result never treats an existing file as proof that this invocation created it. Pure `pack native` handoff promises the native status only. The [selection rules](terminal-agent-discovery.md), [output contract](interaction.md) and [test cases](../development/decision-tests.md) define the checks for the other entries.

Keep the seven entries, shell commands, bilingual output and local or explicit sources. No new agent host, remote discovery, automatic retry of writes or installation history is proposed. The only local writers owned by mo in this scope are the existing language preference and explicit cleanup of confirmed local dangling links. Package, plugin and managed configuration changes stay with their native owners.

## Configuration

`config` lists paths managed by chezmoi. Use the target path to inspect differences, edit the source, apply a single file or bring local changes back into the source. Use `add` for a new file.

A configuration object key consists of `chezmoi`, the path relative to the target root, and the active `destDir`. By default the root equals `$HOME`, so paths like `~/.config/mise/config.toml` work directly. With a custom root, only targets inside that root are accepted, and detail/preview views display both the root and absolute path. `~` always expands to the user's home directory and must still fall inside `destDir`; paths outside the target root are rejected before invoking any targeted `chezmoi` command.

Primary configuration actions: list (with current diffs), `show`, `diff`, `edit`, single-file `apply`, `re-add`, `add`, and `forget`. Entries take home-relative target paths rather than forcing users to remember `dot_` or `private_` source names, while keeping native verb names visible on screen.

`apply` must specify a single file. `chezmoi` applies all targets when invoked without arguments; `mo` never exposes targetless, full-tree, root-directory, or directory `apply` in the UI, nor executes them in non-interactive mode. Full-tree apply is especially dangerous when source and local files already diverge.

Preserve existing templates and chezmoi file permissions (`private_`, `executable_`). If a tool such as mise rewrites a managed file locally, inspect the diff and use `chezmoi re-add` to bring back the intended changes.

Out of scope for `mo`: encryption and password-manager integration, `run_once` scripts, externals, automatic `git commit` or `push`, `init`, `doctor`, `chattr`, macOS system preferences and binary plists, and multi-machine templates. Committing and pushing the dotfiles repository is not a configuration action.

When AI models or agents maintain configuration, they must edit source files through `mo` or `chezmoi`, inspect diffs, and apply a single file — never edit live files directly in `$HOME` or run a full-tree apply when diffs already exist.

## Failure Handling

Once a native command has started, `mo` preserves its output and exit status verbatim. Refusals originated by `mo` (missing binary, targetless `apply`, unclear scope, ambiguous object) use `mo`'s own explanation and exit codes so they are clearly distinguished from native tool failures. `mo` does not offer "retry whole transaction".

After an interrupted execution, the next command operates normally on its own target; to check whether a prior operation finished, run a native status query. `mo` only cleans up its own temporary interactive state, never places locks around native commands, and never records in-flight operations.

`chezmoi` `apply`, `add`, `edit`, and `forget` acquire a write lock on the persistent state database (default `~/.config/chezmoi/chezmoistate.boltdb`) and report `timeout obtaining persistent state lock` on contention. `mo` does not add its own target file locks. See [chezmoi troubleshooting](https://www.chezmoi.io/user-guide/frequently-asked-questions/troubleshooting/#chezmoi-reports-chezmoi-timeout-or-chezmoi-timeout-obtaining-persistent-state-lock).

## Development Boundaries

- Never build an install database or manifest, never copy native payloads, never directly rewrite native configs, and never read or write the legacy `~/.local/state/macops` directory. State comes solely from native readback.
- Built-in terminal agents use mise for lifecycle actions. User registrations are read-only.
- When a native tool lacks a capability, the UI exposes only what it actually supports (for example, viewing config or opening the `chezmoi` editor).
- Before implementing any action, verify the native command's arguments, scope, and behavior locally; record version-specific facts in [Native Tools Reference](../development/native-tools.md).

[Interaction & CLI](interaction.md) · [Terminal UI](terminal-ui.md) · [Architecture](architecture.md) · [Skills & Plugins](skills-and-plugins.md) · [Implementation Plan](../development/native-first-rebuild-plan.md)
