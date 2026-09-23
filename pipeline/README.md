# CropDeck Post-Crop Enhancement Pipeline

A high-performance, low-resource image enhancement engine in Rust designed for sequential art, webnovels, storyboards, comics, and concept sheets.

The pipeline provides two core downstream capabilities triggered after crop extraction:
1. **Interactive Object Picking & Background Removal**: Point-prompted segmentation (MobileSAM) to isolate an individual character or object while eliminating background clutter and secondary scene elements, or automatic salient object detection (BiRefNet-lite / Silueta).
2. **Low-Resource Super-Resolution**: High-fidelity 4x neural upscaling (SRVGGNetCompact / SPAN) with tiled memory bounds (<150 MB peak RAM) and RGBA alpha dilation to prevent dark halo fringing around transparent cutouts.

---

## Documentation Index

The pipeline is documented across dedicated technical specifications:

1. [Architecture & System Design](docs/architecture.md)
   - Component decomposition, execution flow, CropDeck product boundary alignment, and order-of-operations rationale.
2. [Neural Model Registry](docs/models.md)
   - Detailed specifications for SRVGGNetCompact, SPAN, MobileSAM, BiRefNet-lite, input/output tensors, latencies, and licenses.
3. [Algorithmic & Mathematical Specifications](docs/algorithms.md)
   - Exact mathematical models for alpha dilation, tiled inference with cosine seam blending, point prompt coordinate transformations, and alpha mask refinement.
4. [Inference Engines & Setup Guide](docs/engine_guide.md)
   - Comparison of Rust ML engines (`ort`, `tract`, `candle`, `burn`), DirectML/CUDA execution provider setup, and dynamic library linking.

---

## Architecture at a Glance

```mermaid
flowchart LR
    A["Raw Crop\n(CropDeck Export)"] --> B{"Object Point\nClicked?"}
    B -- "Yes (Point Prompt)" --> C["MobileSAM Decoder\n(Isolate Selected Object)"]
    B -- "No (Automatic)" --> D["BiRefNet-lite\n(Salient Foreground)"]
    C --> E["Alpha Mask Refinement"]
    D --> E
    E --> F["Alpha Dilation\n(Color Bleed Pre-Pass)"]
    F --> G["Tiled Neural Upscaling\n(SRVGGNetCompact 4x)"]
    G --> H["Alpha Channel Scaling\n& Lanczos Resampling"]
    H --> I["Enhanced Export\n(PNG / WebP)"]
```

---

## Directory Structure

```
pipeline/
├── Cargo.toml                  # Standalone crate configuration
├── README.md                   # Project overview and index
├── docs/                       # Comprehensive technical specifications
│   ├── architecture.md         # Architecture, integration & sequence
│   ├── models.md               # Model registry, tensors & benchmarks
│   ├── algorithms.md           # Alpha dilation & tiling math
│   └── engine_guide.md         # Rust inference engines & setup
├── models/                     # Local model weight asset repository
│   ├── upscalers/              # SRVGGNetCompact & SPAN ONNX models
│   └── segmenters/             # MobileSAM & BiRefNet ONNX models
├── src/                        # Safe Rust implementation
│   ├── lib.rs                  # Library entry point & pipeline API
│   ├── main.rs                 # Standalone CLI binary
│   ├── config.rs               # Typed configuration models
│   ├── error.rs                # Strongly typed error handling (thiserror)
│   ├── geometry.rs             # 2D coordinates & bounding box math
│   ├── alpha.rs                # Optimized safe Rust alpha dilation
│   ├── tiling.rs               # Seam-blended tiling engine
│   ├── postprocess.rs          # Mask smoothing & target tier fitting
│   └── models/                 # Model abstractions & ONNX runners
│       ├── mod.rs              # Engine traits
│       ├── upscaler.rs         # Neural upscaler runner
│       └── segmenter.rs        # Neural segmenter runner
└── tests/                      # Algorithmic & integration tests
    └── integration_test.rs     # Tiling, alpha dilation & pipeline tests
```

---

## Usage Guide

### CLI Invocation

The standalone binary can be executed directly from terminal or invoked by CropDeck's post-processing hook:

```bash
# Interactive object picking: point prompt at (320, 450) and upscale to 1024x1536
cropdeck-pipeline \
  --input exports/crop_001.png \
  --output exports/crop_001_isolated.png \
  --point-x 320 \
  --point-y 450 \
  --model anime-compact-4x \
  --target-width 1024 \
  --target-height 1536

# Automatic background removal and 4x upscaling
cropdeck-pipeline \
  --input exports/crop_002.png \
  --output exports/crop_002_isolated.png \
  --auto-isolate \
  --model anime-compact-4x

# Pure upscaling (preserve existing background)
cropdeck-pipeline \
  --input exports/crop_003.png \
  --output exports/crop_003_4x.png \
  --model anime-compact-4x
```

### JSON IPC Invocation

CropDeck passes jobs asynchronously via JSON:

```bash
cropdeck-pipeline --batch-manifest task.json
```

Where `task.json` contains:

```json
{
  "version": 1,
  "source_image": "exports/panel_005.png",
  "destination_image": "exports/panel_005_isolated.png",
  "isolation": {
    "mode": "point_prompt",
    "point": { "x": 412, "y": 290 }
  },
  "upscale": {
    "model": "srvggnet_compact_anime_x4",
    "target_dimensions": [1536, 2048],
    "tile_size": 512,
    "tile_padding": 32
  },
  "tight_bounding_box": false
}
```

---

## Core Principles

- **Zero Core Bloat**: CropDeck's core binary retains its fast, pure Rust GUI architecture without being encumbered by C++ deep learning runtimes.
- **Constant Memory Footprint**: Seam-blended tiling restricts working memory consumption to <150 MB regardless of source dimensions.
- **Clean Alpha Boundaries**: Pre-upscale alpha dilation eliminates the black halo fringing common in naive super-resolution on transparent images.
- **Safe, Idiomatic Rust**: Conforms strictly to Rust best practices, eliminating unsafe code, unwraps in library code, and undocumented panics.
