English | [简体中文](../zh-CN/development/devnorm-4-feedback.md)

# DevNorm 4.0.0 Field Notes

This page records practices in DevNorm 4.0.0 that still need refinement based on macops usage. See the [Implementation Plan](native-first-rebuild-plan.md) for phase outcomes.

| Situation encountered | Suggestion for DevNorm |
| --- | --- |
| Resuming an existing candidate required manually hunting down the candidate fingerprint, prior goals, and authorizations | Add a legacy-project resumption example to the task template showing "implementation reviewed, real acceptance missing evidence, and another gate failing" coexisting, with clear ownership for each follow-up |
| When a precheck failed, business test cases never started | Provide a parent/child execution example in the acceptance reference recording precheck exit code, `not_run` cases, and `Pending` acceptance together |
| Reading code and docs made it easy to mistake author-side Cargo passes for working project entrypoints | Include a real-entrypoint gate precheck in the resumption example, verified with both present and missing check scripts |
| Standard homepage and install page displayed different versions | Show the package version at the entrypoint, and document the version relationship between the standard and capability packs in the index |
| After exit-status changes, indirect assertions in older tests lost coverage | Require test-migration examples to directly assert the side effects originally guarded by the legacy test |
| Terminal command latency conflated initial paint, entering details, and leaving details | Add segmented terminal examples to performance measurement guidance using new output after each keystroke as segment boundaries |
| Native declarations can land in a different location than the actual written file | Require thin-wrapper acceptance examples to check native declarations, before/after files, and native records together |

Start by piloting these patterns on one resumed project and one greenfield project.
