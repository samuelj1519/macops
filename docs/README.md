English | [简体中文](zh-CN/README.md)

# mo Project Documentation

This directory maintains the current product specification, architecture boundaries, native tool references, and development verification standards for `macops` (`mo` v0.2.1).

## Quick Entry

- Installation and everyday usage: see root [README.md](../README.md).
- Read-only inspection and recommendation workflow for AI agents: see the [mo Agent Skill](../skills/mo/SKILL.md) and [Command Reference](../skills/mo/references/commands.md).
- Current baseline, settled decisions, and known limits: see the [Implementation Plan](development/native-first-rebuild-plan.md).

## Product & Design

- [Product Spec](design/native-first-rebuild.md): Product positioning, scope, configuration workflow, error handling, and development boundaries.
- [Interaction & CLI](design/interaction.md): Shared command shape, object targeting, filtering, language flags, preview and native handoff, output formats, and exit codes.
- [Terminal UI](design/terminal-ui.md): Zero-`ratatui` inline rendering, navigation, action dock, pack column alignment, operation transcript, colors, and width rules.
- [Architecture](design/architecture.md): Native-first principles, object identity, shared operations, pre-write checks, localization, and dependencies.
- [Skills & Plugins](design/skills-and-plugins.md): Shared skill roots, host capability packs, Codex plugins and marketplaces, and read-only host settings.
- [Terminal Agent Discovery](design/terminal-agent-discovery.md): Built-in and user-defined agent discovery and display rules.

## Development & Verification

- [Implementation Plan](development/native-first-rebuild-plan.md) separates the `dbf8597` baseline, proposed changes, review scope and implementation order.
- [Decision tests](development/decision-tests.md) define independent expectations, counterexamples and acceptance for each change.
- [Verification & Acceptance](development/verification.md): Review roles, Cargo check gates, 12 safety redline contracts, and real-host acceptance scenarios.
- [Invariants & Property Tests](development/invariants-and-proofs.md): Model freeze and drift lessons, pure-logic proofs, and historical bug-to-test mapping.
- [Native Tools Reference](development/native-tools.md): Direct metadata locations, write commands, and readback paths for each native tool.
- [Formal Models](development/models/README.md): Frozen TLA+ models and verification notes (reference only).
- [DevNorm 4.0.0 Notes](development/devnorm-4-feedback.md): Actionable workflow feedback and process notes.
