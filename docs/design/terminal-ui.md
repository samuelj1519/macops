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
| Matrix | Symbol matrix for skills x agents or plugins x Claude profiles, with an evidence line beneath the focused cell |

The main menu is a loop: pressing `Esc` inside any entry steps back layer by layer until returning to the main menu, where you can enter another view; only `q` on the root menu or `Ctrl+C` exits `mo`. Headers display breadcrumbs such as `mo › Plugins › claude-kimi › superpowers@official`.

| Key | Behavior |
| --- | --- |
| `↑`/`↓`, `k`/`j` | Move one row |
| `PgUp`/`PgDn` | Scroll one page |
| `Enter` | Open detail; execute focused action in the action dock; submit only marked items when multi-select is active |
| `Esc` | Clear active search first, then step back one level |
| `q` | Quit on root screen; equivalent to `Esc` on sub-screens |
| `/` | Fuzzy-filter the current list |
| `Space` | Toggle multi-select or mark in matrix |
| `Tab` | Switch focus between list/content and action dock |

Letter keys act as text input only when the search box is focused, and typed input is always visible — there is no hidden input buffer.

## Action Dock

The action dock at the bottom of a detail screen lists actions available for the focused object. Whichever action is focused, the dock displays its semantic native command and scope, such as `$ mise upgrade node@22.12.0  scope global`. Because the preview is already visible when pressing `Enter`, `mo` writes the transcript header into terminal history and hands off the terminal immediately with no extra confirmation dialog. Execution details (`PATH` deltas, absolute binary paths, temporary prefixes) stay hidden by default and appear only in verbose mode.

## Operation Transcript

| Section | Displayed Content |
| --- | --- |
| Preview | Title naming action and object; headerless two-column table for scope, version, and path; full command on its own line left to soft-wrap by the terminal without inserting hard line breaks |
| Native output | `── Native command` and `── Native output · <tool>` share the same divider style and magenta color; progress bars, prompts, and editors run directly on the native terminal |
| Result | First line states the verdict (e.g., `✓ Uninstalled node 22.12.0`), followed by native exit status and same-key readback |

When a menu-initiated write succeeds and readback is verified, the transcript stays in scrollback and `mo` automatically returns to the object's refreshed detail view; when a write fails, remains unverified, or is interrupted, `mo` shows `↵ Back` and waits for `Enter` or `Esc` before resuming browse mode. Uninstalled or forgotten objects return to the parent list. Direct CLI writes return to the shell after readback. `--preview` stops after the preview section.

## Color and Symbols

| Meaning | Color | Monochrome Symbol |
| --- | --- | --- |
| Focus | Cyan | `›` |
| Success, installed, verified | Green | `✓` |
| Unverified, upgradable, drift | Yellow | `?`, `↑`, `≠` |
| Failure, destructive action | Red | `✗` |
| Native command & output boundaries | Magenta | `$` |
| Secondary information | Bright black (`90`) | Plain |

Only titles are bold. Color never carries meaning alone — every state has a dedicated symbol. Matrix cells use `✓` enabled, `·` disabled, `?` unverified, `⇄` same target, and `⌀` not found.

Any non-empty `NO_COLOR` disables ANSI color while preserving structure (`NO_COLOR=""` has no effect). When stdout or stderr is redirected, `TERM=dumb`, or `--json` / `--format tsv` is passed, `mo` emits plain text or machine-readable output without drawing the interactive UI. Color mode, interactivity, and display language are determined once at startup and shared across all output.

## Width

| Terminal Width | Layout |
| --- | --- |
| `< 80` columns | List shows only name, status, and version, with manager abbreviation beside the name; matrices transpose |
| `>= 80` columns | Show all distinguishing columns |

Column compression follows each column's declared priority; distinguishing columns such as paths and IDs may compress but are never dropped. Paths elide the middle while preserving both head and tail. Degraded layouts separate fields with two ASCII spaces, never full-width spaces.

References: [Clack Prompts](https://github.com/bombshell-dev/clack/tree/main/packages/prompts) start/end markers, [uv](https://docs.astral.sh/uv/reference/cli/) color detection, [GitHub CLI](https://cli.github.com/manual/gh_help_formatting) TTY vs. script formatting, and [NO_COLOR](https://no-color.org/).
