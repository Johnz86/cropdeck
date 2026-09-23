# Pipeline Architecture & Integration Specification

## 1. Overview

The post-crop enhancement pipeline is designed as an autonomous, modular image processing engine in Rust. It serves as a specialized downstream processing stage executed after CropDeck completes its primary extraction loop.

The pipeline accomplishes two core objectives:
1. **Subject Isolation / Background Removal**: Either interactive (point-prompted selection of a single character or object within a crowded crop) or automatic (salient object detection).
2. **Low-Resource Super-Resolution**: Upscaling the resulting crop or cutout to high-resolution generation targets using lightweight neural architectures while preserving alpha transparency and preventing edge contamination.

---

## 2. Product Boundary & Separation of Concerns

CropDeck's architectural directives explicitly mandate that embedded neural network runtimes remain outside the core application binary:
- **Core Stability**: CropDeck remains a fast, lightweight native workstation with no C++ runtime baggage or heavy dynamic library dependencies.
- **Modular Pipeline**: The enhancement pipeline operates either as an independent CLI utility (`cropdeck-pipeline`) or as a loosely coupled workspace crate (`pipeline`).
- **Post-Processing Contract**: In accordance with the external post-processing roadmap item, CropDeck invokes the pipeline asynchronously upon export completion.

---

## 3. System Workflow & Data Flow

```mermaid
sequenceDiagram
    autonumber
    actor User
    participant UI as CropDeck Workspace
    participant Export as Export Worker
    participant Pipe as Pipeline Engine
    participant FS as Local Filesystem

    User->>UI: Position CropRect & Click Object Point
    User->>UI: Press Capture (Space / Enter)
    UI->>Export: Submit Raw Export Task
    Export->>FS: Write Baseline Crop (PNG)
    Export->>Pipe: Dispatch Post-Processing Task (JSON / CLI)
    Note over Pipe: Execute Segmentation & Upscaling
    Pipe->>FS: Write Enhanced Output (capture_enhanced.png)
    Pipe->>UI: Signal Completion & Metrics
    UI->>User: Update Footer Status
```

### 3.1 Interaction Capture

When the user activates "Isolate Object" mode in the CropDeck interface:
1. The user positions the crop rectangle over the desired portion of the tall sequential image.
2. Clicking inside the active crop records the pointer position relative to the crop's top-left corner:
   - `crop_x = pointer_x - crop_rect.x`
   - `crop_y = pointer_y - crop_rect.y`
3. If no point is clicked, the pipeline defaults to automatic salient object detection or bypasses background removal based on configuration.

### 3.2 Asynchronous Handoff

Upon capture, CropDeck writes the authoritative baseline export. It then passes an enhancement specification either via a typed command line invocation or IPC:

```json
{
  "version": 1,
  "source_image": "/path/to/exports/page_004_001.png",
  "destination_image": "/path/to/exports/page_004_001_enhanced.png",
  "isolation": {
    "mode": "point_prompt",
    "point": { "x": 312, "y": 480 }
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

## 4. Execution Pipeline Sequence

The pipeline executes stages in strict dependency order:

```
[Input Crop]
      │
      ▼
┌───────────────────────────────────────────────┐
│ Stage 1: Subject Isolation                    │
│ - Point prompt: MobileSAM Mask Decoder        │
│ - Automatic: BiRefNet-lite Salient SOD        │
│ - Output: Alpha Matte (0.0 - 1.0)             │
└───────────────────────────────────────────────┘
      │
      ▼
┌───────────────────────────────────────────────┐
│ Stage 2: Canvas Geometry & Trimming           │
│ - If tight bounding box requested:            │
│   Compute non-zero alpha bounding box         │
│   Crop RGB and Alpha to bounds                │
│ - Else: Maintain original aspect ratio        │
└───────────────────────────────────────────────┘
      │
      ▼
┌───────────────────────────────────────────────┐
│ Stage 3: Alpha Dilation (Fringe Prevention)   │
│ - Dilate RGB colors from opaque boundary      │
│   into fully transparent neighboring pixels   │
│ - Result: Neutralizes dark/white halos        │
└───────────────────────────────────────────────┘
      │
      ▼
┌───────────────────────────────────────────────┐
│ Stage 4: Tiled Neural Super-Resolution        │
│ - Tile RGB into 512x512 chunks + 32px padding │
│ - Run SRVGGNetCompact 4x inference            │
│ - Blend overlapping seams (cosine window)     │
│ - Upscale Alpha channel (Lanczos3 / Guided)   │
└───────────────────────────────────────────────┘
      │
      ▼
┌───────────────────────────────────────────────┐
│ Stage 5: Target Resampling & Final Assembly   │
│ - Recombine upscaled RGB and Alpha            │
│ - Lanczos3 resample to exact target tier      │
│ - Encode to PNG or Lossless WebP              │
└───────────────────────────────────────────────┘
      │
      ▼
[Enhanced Output]
```

### 4.1 Rationale for Order of Operations

1. **Segmentation Precedes Upscaling**:
   - An un-upscaled crop of 512x512 contains 262,144 pixels. A 4x upscaled version contains 4,194,304 pixels (16x more data).
   - Running segmentation first executes 16 times faster and consumes 16 times less memory.
   - Secondary objects and background clutter are discarded before allocating compute for upscaling.
2. **Alpha Dilation Precedes Neural Super-Resolution**:
   - Neural convolutional filters operate locally across pixel neighborhoods. If transparent pixels contain zeroed black bytes `(0, 0, 0, 0)`, the filter averages visible boundary pixels with black, causing dark halos.
   - Pre-dilating visible edge colors into the zero-alpha zone ensures boundary convolutions sample matching color values.
3. **Lanczos Downscaling Succeeds Neural Upscaling**:
   - The neural model performs a fixed 4x enlargement, reconstructing crisp geometric edges and textures.
   - Downscaling the resulting 4x asset to the user's selected resolution tier (e.g. 1024x1536) retains super-resolved sharpness without aliasing.

---

## 5. Error Recovery & Isolation

- **Non-Destructive Guarantee**: The original crop receipt produced by CropDeck is never modified or deleted. Failures in the enhancement pipeline log detailed diagnostic errors but do not invalidate the base export.
- **Out of Memory Protection**: Tiled inference strictly bounds working memory. The maximum buffer size allocated at any point is proportional to `tile_size * scale_factor`, not source image dimensions.
- **Graceful Fallback**: If hardware acceleration (DirectML / CUDA) fails during session initialization, the pipeline falls back to multi-threaded CPU inference.
