English | [简体中文](../zh-CN/design/terminal-ui.md)

# mo Terminal UI & Visual Design

Browse screens answer "where am I, what is selected, and what can I do next?" Operation transcripts answer "what did `mo` hand off, what did the native tool return, and what did readback find?"

## Rendering

The interface renders inline without entering the alternate screen, keeping terminal scrollback intact so commands remain copyable. Implementation relies solely on `crossterm` for raw mode, key events, and `Event::Resize`, plus `unicode-width` and `unicode-segmentation` for grapheme-cluster display width; `ratatui` is not used. Redraws overwrite only the active render region and reflow immediately on resize. Before handing off the terminal, `mo` clears the browse area and restores termios; after the native command exits, it re-enters browse mode.

All displayed strings pass through one shared sanitizer: control characters, ANSI/OSC escape sequences, and bidirectional override characters are never emitted raw to the terminal. Truncation and wrapping split strictly on grapheme boundaries so no input can trigger out-of-bounds panics or infinite loops.

UI copy is resolved once at startup from `--lang`, `MO_LANG`, and `~/.config/macops/config.toml` (default `en`, supports `zh-CN`), and column width calculations use the true grapheme display width of the active language.

## Screens and Navigation

| Screen | Contents |
| --- | --- |
| Main menu | Entries with one-line descriptions; root footer shows `q quit` |
| List | Breadcrumb header, filter row, aligned columns, bottom key bar; source progress and failure summaries in footer |
| Detail | Two-column field/value layout with wrapped long values and continuous scrolling; capability pack detail hoists source and root directory once and aligns members in columns below (two-column alignment when version/status differs, multi-column on wide screens otherwise); action dock at bottom |
| Matrix | Read-only table of invocation status by skill and agent |

Press `Esc` to step back one level. Quit from the main menu with `q` or `Esc`. A plugin opens directly from the Codex list. Its detail title is the full ID, such as `demo@local`.

| Key | Behavior |
| --- | --- |
| `↑`/`↓`, `k`/`j` | Move one row |
| `PgUp`/`PgDn` | Scroll one page |
| `Enter` | Open detail; execute focused action in the action dock; submit only marked items when multi-select is active |
| `Esc` | Clear active search first, then step back one level |
| `q` | Quit on root screen; equivalent to `Esc` on sub-screens |
| `/` | Fuzzy-filter the current list |
| `Space` | Toggle a mark in multi-select lists |
| `Tab` | Move down one row |

Use `/` to start a search explicitly. At rest, digits select by number and navigation shortcuts retain their actions. Other unbound printable characters can start a visible search. The active search field receives text.

## Action Dock

The action dock at the bottom of a detail screen lists actions available for the focused object. Whichever action is focused, the dock displays its semantic native command and scope, such as `mise upgrade --global http:grok`. Because the preview is already visible when pressing `Enter`, `mo` writes the transcript header into terminal history and hands off the terminal immediately with no extra confirmation dialog.

## Operation Transcript

| Section | Displayed Content |
| --- | --- |
| Preview | Title naming action and object; headerless two-column table for scope, version, and path; full command on its own line left to soft-wrap by the terminal without inserting hard line breaks |
| Native output | `── Native command` and `── Native output · <tool>` share the same divider style and magenta color; progress bars, prompts, and editors run directly on the native terminal |
| Result | First line states the five-state verdict (for upgrades: `✓ Upgraded`, `= Not upgraded (unchanged)`, `✗ Upgrade failed`, `✗ Upgrade verification failed`, or `? Upgrade result unverified`), with reason/flag hints when unchanged; native exit status and same-key readback follow |

After a menu action completes with a verified change, the transcript stays in scrollback and `mo` automatically returns to the object's refreshed detail view with a `Last action · ...` banner at the top so the redraw never hides the outcome. On failure, unchanged result, unmet intent, partial effects, unresolved evidence, or interruption, `mo` shows `↵ Back` and waits for `Enter` or `Esc` before resuming browse mode (refreshing the detail view with the banner if the object still exists). Uninstalled or forgotten objects return to the parent list. Direct CLI writes return to the shell after readback. `--preview` stops after the preview section.

## Color and Symbols

| Meaning | Color | Monochrome Symbol |
| --- | --- | --- |
| Focus | Cyan | `›` |
| Success, installed, verified | Green | `✓` |
| Unverified, upgradable, drift | Yellow | `?`, `↑`, `≠` |
| Failure, destructive action | Red | `✗` |
| Native command & output boundaries | Magenta | `$` |
| Secondary information | Bright black (`90`) | Plain |

Each state has a visible label. The skill matrix uses `✓` for applicable, `on` for enabled, `off` for disabled, `man` for restricted, `OFF` for globally disabled, `—` for not applicable and `?` for unverified.

Any non-empty `NO_COLOR` disables ANSI color while preserving structure (`NO_COLOR=""` has no effect). When stdout or stderr is redirected, `TERM=dumb`, or `--json` / `--format tsv` is passed, `mo` emits plain text or machine-readable output without drawing the interactive UI. Color mode, interactivity, and display language are determined once at startup and shared across all output.

## Width

Reflow from available cells and actual content. If a matrix cannot fit, show the facts under each skill. Keep the selection through a resize. Elide long paths in the middle where possible. The full argument remains available in the preview. The [terminal tests](../development/decision-tests.md) separate wide-layout assertions from normal 80-column use.

References: [Clack Prompts](https://github.com/bombshell-dev/clack/tree/main/packages/prompts) start/end markers, [uv](https://docs.astral.sh/uv/reference/cli/) color detection, [GitHub CLI](https://cli.github.com/manual/gh_help_formatting) TTY vs. script formatting, and [NO_COLOR](https://no-color.org/).
