# CropDeck

**Fast native tool to slice massive images into strictly locked aspect ratio frames. Offline, keyboard driven, and built with Rust.**

CropDeck is a desktop application for crop extraction. It keeps crop geometry in source image pixels, renders only nearby sections of very tall sources as bounded GPU tiles, and performs decoding and encoding on background workers so the interface remains responsive.

## Highlights

- Locked catalog and custom aspect ratios with exact generation oriented size presets.
- Native resolution display that scales down only when the source exceeds the available width.
- Keyboard and pointer workflows with edge scrolling, viewport zoom, and magnetic size snapping.
- Naturally sorted image queues, recursive folder scanning, recent sources, crop history, and capture-and-advance.
- Drag and drop of one image, several images, or one folder, with the pending source named before the drop lands.
- Docked format bar with numbered ratio chips and a size rail that never interrupts the canvas.
- Background image loading with neighbor prefetch and a configurable decoded-source cache.
- Visible-tile GPU residency with bounded per-frame uploads and distant-tile release.
- Half-resolution display copy for zoomed-out views of very wide sources.
- Non-blocking PNG, JPEG, and lossy WebP export with collision-safe filenames.
- Clipboard copy of the current crop and file manager reveal of the last export on Windows and Linux.
- Optional, sequential post-processing pipelines after export or on demand, with a catalog-driven editor and a live run queue.
- Local configuration and offline core operation with no accounts or telemetry.

## Supported formats

| Capability | Formats |
| --- | --- |
| Input | JPEG, PNG, WebP |
| Output | PNG, JPEG, lossy WebP |

## Download

Each release is published automatically when a new version reaches master, with single-file builds
that embed the application icon:

| Platform | Asset |
| --- | --- |
| Windows x86_64 | `cropdeck-<version>-windows-x86_64.exe` |
| Linux x86_64 | `cropdeck-<version>-linux-x86_64.AppImage` |
| Linux aarch64 | `cropdeck-<version>-linux-aarch64.AppImage` |

A `SHA256SUMS.txt` file accompanies every release. AppImages need the execute bit set before
launching. On first launch the AppImage registers its desktop entry and icons in the user's
data directory, so CropDeck appears in the application menu and dock with its own icon. Icons and the desktop entry live in `assets/` and are regenerated with
`python assets/generate_icons.py`.

## Build and run

CropDeck requires Rust 1.95 or newer. From a repository checkout, run:

```shell
cargo run --release
```

Release profile uses full link-time optimization. Native application uses the eframe `glow` renderer and targets Windows x64, Linux x64, and Linux ARM64.

## Basic operation

Open an image or folder, choose a ratio and size, position the crop, and press Space or Enter to
capture. The complete control reference, detailed workflows, and practical examples are in the
[workflow guide](docs/workflows.md).

The Performance section in Settings controls the decoded image cache from 128 MiB to 16 GiB. Its
default is 1 GiB.

Pipelines are disabled until configured. Open File, Pipelines, Configure to create one, select
tasks and a trigger, or configure an external command. Ctrl+P opens a central pipeline picker;
after choosing one, the toolbar shows Play and Stop icons. Play or Ctrl+P processes the last
export, or opens a file picker when there is no export yet. Stop clears the quick selection while
any running job continues. Pipelines without a separate output folder use the crop destination
from Settings. The bundled `cropdeck-pipeline`
executable must be built separately and placed beside
CropDeck or on `PATH`; current release archives contain only the core application. External
pipeline programs can access the network when configured, while CropDeck itself does not.

## Documentation

| Document | Purpose |
| --- | --- |
| [Workflow guide](docs/workflows.md) | Use cases, operating instructions, controls, and examples |
| [Product direction](docs/product.md) | Product principles, boundaries, and current capabilities |
| [Development guide](docs/development.md) | Architecture, invariants, and agent workflow |
| [Roadmap](docs/roadmap.md) | Planned work that is not yet implemented |
| [Implementation decisions](docs/implementation.md) | Dependency choices, design rationale, and performance characteristics |
| [Post-processing pipeline](pipeline/README.md) | Standalone upscaling, background removal, resizing, depth, and transcription tool |

## Development

Read [AGENTS.md](AGENTS.md) and the [development guide](docs/development.md) before contributing.
The required local checks are:

```shell
cargo fmt --all --check
cargo build
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo build --release
```

The repository is a Cargo workspace whose default member is the application. Developer tasks live
in the `xtask` crate and run as `cargo xtask <task>`.

## License

CropDeck is licensed under either the MIT License or the Apache License 2.0, at your option.
