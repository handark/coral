# Coral

A macOS terminal that takes the best of Warp (blocks, IDE-style editor, AI
suggestions) and Ghostty (speed, native feel, shell integration), written in
Rust on GPUI. See [PLAN.md](PLAN.md) for the full plan.

Status: **Phase 0**. Two measured prototypes and the design tokens. No app yet.

## Layout

| Path | What |
|---|---|
| `crates/coral_theme` | Design tokens (colors, type, spacing, motion) and the Coral Dark theme, with WCAG contrast tests |
| `spikes/spike_common` | Shared spike code: PTY session, GPUI terminal view, key encoding, benchmark harness |
| `spikes/spike_ghostty` | Prototype on `libghostty-vt` |
| `spikes/spike_alacritty` | Prototype on `alacritty_terminal` |
| `bench-results/` | Raw benchmark JSON |
| `docs/adr/` | Architecture decisions |
| `design/` | HTML mockups |

## Build

Requirements: macOS, Rust (stable), Homebrew `zig@0.15` (keg-only). Xcode is
not required; GPUI compiles its Metal shaders at runtime.

```bash
brew install zig@0.15
script/cargo build --release
```

Always build through `script/cargo`: it puts Zig 0.15 first in `PATH`.

## Run the prototypes

```bash
target/release/spike_ghostty            # window running your $SHELL
target/release/spike_alacritty
target/release/spike_ghostty --bench    # headless benchmark, prints JSON
```

Environment knobs: `CORAL_FONT` (default Menlo), `CORAL_OPACITY` (default 0.94,
below 1 enables blur).

## Checks

```bash
script/cargo fmt --all --check
script/cargo clippy --workspace --all-targets -- -D warnings
script/cargo test --workspace
```
