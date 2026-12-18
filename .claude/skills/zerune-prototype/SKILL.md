---
name: zerune-prototype
description: Build or iterate on native UI prototypes, mockups, and design comparisons in the Zerune desktop dev playground. Use for Zerune screen ideas, clickable flows, motion studies, or translating HTML previews and screenshots into Rune stories. Production feature work and chat-only UI outlines have separate workflows.
---

# Zerune playground prototypes

Make the design explorable inside Zerune. Default to a native story for a Zerune mockup. Honor an explicit request for another format. When given an HTML mock, extract its content, states, and interactions. Let the running app supply fonts, spacing, colors, and controls. Preserve the source artifact.

## Choose a stage

Work from the Zerune checkout. Follow its AGENTS.md, including fff for searches and the official-source guidance. Inspect the closest existing story and the production component it exercises. Reuse an existing story for iterations when that preserves its original purpose.

- For a timeline or composer, use `Story::session` or `Story::composer` with realistic fixture events. See `apps/desktop/src/stories/prototypes/timeline_real.rs` for motion, replay, and knobs.
- For a new page or panel, use a custom `stage`. See `apps/desktop/src/surfaces/review/stories.rs` for native controls. If present, `apps/desktop/src/stories/prototypes/pull_requests/mod.rs` shows how to embed a plugin panel in a page without duplicating its tab strip.
- For plugin-owned UI, first look for a fixture entry point in the plugin. A fresh playground App can lack the plugin. See `apps/desktop/src/stories/usage.rs` for `crate::plugin_host::boot_builtin`. Seed local data before the first read, start only the required built-in, then resolve its surface. Check that the body actually renders.

## Build the interaction

Keep new story code and sample data together under `apps/desktop/src/stories/prototypes/`, behind the existing native `stories` feature. Declare the module in `prototypes/mod.rs`. Register the exact same literal `Prototypes/Name` in `crate::stories::STORY_LIST` and `apps/desktop/src/stories/order.rs`. Check the current API in `apps/desktop/src/stories/mod.rs`.

A custom registration has this shape with local `setup` and `view` functions. Replace the illustrative names and variants.

```rust
use crate::stories::{Story, replay, stage};

rune_register::register!(crate::stories::STORY_LIST: Story = [
    Story {
        path: "Prototypes/Project picker",
        scene: |s| {
            setup(s);
            stage(s, view);
        },
        knobs: &[],
        keys: &[replay(|s, _| setup(s))],
        variants: &[("Recent projects", 0), ("No matches", 1)],
    },
]);
```

- Open on the decision the user wants to see. Make the main path clickable. Give alternatives the same sample content so differences are easy to judge. Use named variants for direct entry and knobs only for values worth tuning.
- Read `*s.fixture_run.variant` during setup. Reset story-owned state on replay. Keep interactive modes in an enum with a single transition function in a story-local kernel slot, initialized via `get_or_default`. Leave controls already owned by a real component to that component.
- Use the real renderer and palette wherever available. Pass measured stage dimensions to embedded panels. Use stable keys for controls. Keep the prototype isolated from production routes and persistent user data. Simulate consequential actions locally, including sending, publishing, or mutating a checkout. Check real component callbacks before wiring them in.

## Build and inspect live

The usual `scripts/dev-fast.sh` skips stories. From the repository root, substitute the actual story path and run the native build with stories enabled.

```sh
cargo run --profile dev-fast -p opencode-desktop --no-default-features --features knobs,stories -- --fixture --playground "Prototypes/Project picker"
```

Include any additional features the component requires. For repeat launches use `target/dev-fast/zerune --fixture --playground "Prototypes/Project picker"`. Add `--variant 2` for the second variant. The CLI counts from one. In a stories-enabled dev build, ⌘⇧D opens the playground on macOS and R replays the story.

Inspect the content, primary interactions, replay, and relevant wide and narrow layouts in the running app. For background inspection on macOS or Linux, append `--inspect-background --inspect-socket <private-temp-dir>/inspect`. Use the live inspector described in `docs/diagnostic-capture.md`. Read `tree` for rendered labels and bounds, use `input` for clicks and `window.resize` for layout. Close only the inspection instance you launched. Follow the repository's no-tests rule.

If the story is missing, check the feature flag, module declaration, and registered path. The tables guardrail scans Git-indexed source files. For new files, a temporary Git index can include them without changing the user's staging area.

Give the user the exact playground path and launch command, the controls or variants to explore, which parts are simulated, and what you inspected. Report any verification gaps.
