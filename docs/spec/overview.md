# Engineering specifications

The [feature index](INDEX.md) tracks implementation work by ID. Individual specs describe design goals, test cases and historical decisions. A completed entry can include simulated Windows behavior or a lab-only check. For current user-facing instructions, start with the [user guide](../guide.md) and [privacy notes](../privacy.md).

| Area | Reference |
| --- | --- |
| Search | [Ranking rules](fuzzy-search.md) and [test cases](../../tests/ranking.toml) |
| Interface | [Design tokens](design-tokens.toml) and [shortcut design](shortcuts.md) |
| Platform | [Windows integration](win32-apis.md) and [stack](stack.md) |
| Integrations | [AI providers](ai-byok.md) and [extensions](extensions-api.md) |
| Testing | [Local workflow](../development.md), [lab design](test-harness.md) and [performance budgets](perf-budgets.toml) |

Use `cargo xtask spec show CORE-08` to inspect one feature. The generated index and per-feature verification notes are engineering records. Release changes are summarized in the [changelog](../../CHANGELOG.md).
