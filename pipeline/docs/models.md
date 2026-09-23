# Neural Model Registry & Specifications

## 1. Overview

This document catalogs the recommended neural network architectures for low-resource super-resolution, interactive object picking, and background removal within the CropDeck pipeline. All models are selected for their high inference throughput, compact parameter footprint, and compatibility with the ONNX runtime.

---

## 2. Super-Resolution Models

### 2.1 Model Comparison Matrix

| Architecture | Variant | Parameters | File Size (FP16) | Native Scale | Ops / FLOPs | Primary Domain | License |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **SRVGGNetCompact** | `realesr-animevideov3` | 1.67M | 3.4 MB | 4x | ~40 GFLOPs (512x512) | Anime, manga, line art, webtoons | BSD-3-Clause |
| **SRVGGNetCompact** | `realesr-general-x4v3` | 1.67M | 3.4 MB | 4x | ~40 GFLOPs (512x512) | Concept art, photos, 3D renders | BSD-3-Clause |
| **SPAN** | `SPAN-S` / `SPANPlus` | 1.15M | 2.4 MB | 4x | ~32 GFLOPs (512x512) | High-contrast illustrations | MIT / Apache 2.0 |
| **SAFMN** | `SAFMN-L` | 0.45M | 0.9 MB | 4x | ~12 GFLOPs (512x512) | Ultra-low power / battery-saver | MIT |
| **OmniSR** | `OmniSR-X4` | 0.82M | 1.7 MB | 4x | ~25 GFLOPs (512x512) | Complex structural patterns | Apache 2.0 |

### 2.2 Deep Dive: SRVGGNetCompact

SRVGGNetCompact is the primary recommended architecture for CropDeck due to its computational simplicity and absence of complex attention operations:

- **Network Structure**:
  - Input: `(1, 3, H, W)` float32 normalized to `[0.0, 1.0]`.
  - Feature extraction: 16 convolutional layers with 64 channels, 3x3 kernels, and PReLU non-linearities.
  - Upsampling: Sub-pixel convolution (`PixelShuffle` / `DepthToSpace`) scaling spatial dimensions by 4x.
  - Output: `(1, 3, 4*H, 4*W)` float32 clamped to `[0.0, 1.0]`.
- **Operational Profile**:
  - Memory access pattern is strictly contiguous and sequential.
  - Highly parallelizable via CPU SIMD (AVX2, AVX-512, NEON) and GPU tensor cores.
  - Zero dynamic shape limitations; accepts arbitrary tile sizes.
- **Latency Benchmarks (512x512 Tile)**:
  - NVIDIA RTX 4070 (DirectML / CUDA): ~11 ms
  - Apple M-series / AMD Ryzen 9 7950X (CPU SIMD): ~180 ms
  - Intel Core i7-12700H (CPU SIMD): ~220 ms

### 2.3 Deep Dive: SPAN (Swift Parameter-Free Attention Network)

SPAN is the secondary recommended architecture, balancing the structural fidelity of transformer models with the speed of pure convolutions:

- **Key Innovation**: Replaces standard multi-head self-attention with symmetric parameter-free activation layers, eliminating the quadratic memory complexity of standard attention mechanisms.
- **Visual Characteristics**: Exceptional performance on fine ink lines and typography without ringing or halos.

---

## 3. Object Picking & Background Removal Models

### 3.1 Model Comparison Matrix

| Model | Task Type | Architecture | Parameters | File Size (FP16) | Input Resolution | License |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **MobileSAM** | Interactive Point / Box Prompt | TinyViT Encoder + SAM Decoder | 9.6M total | 49 MB total | 1024x1024 (padded) | Apache 2.0 |
| **SAM 2.1 Hiera-Tiny** | Interactive Point / Box Prompt | Hiera-Tiny + Memory Decoder | 38.9M total | 111 MB total | 1024x1024 (padded) | Apache 2.0 |
| **BiRefNet-lite** | Automatic Salient Object Detection | Bilateral Reference Net (Lite) | ~40M | 105 MB | 1024x1024 dynamic | MIT |
| **Silueta** | Automatic Salient Object Detection | Compact U-Net | 11.2M | 43 MB | 320x320 | Apache 2.0 |
| **U2-Netp** | Automatic Salient Object Detection | Miniature U-Net | 1.1M | 4.7 MB | 320x320 | Apache 2.0 |

### 3.2 Deep Dive: MobileSAM (Interactive Object Picking)

MobileSAM is uniquely suited to the requirement of picking an individual character or object out of a busy scene:

- **Separation of Encoder and Decoder**:
  - **Image Encoder (`mobilesam_vit_t.onnx`, ~26 MB)**:
    - Input: `(1, 3, 1024, 1024)` normalized image tensor.
    - Output: Image feature embedding `(1, 256, 64, 64)`.
    - Execution Frequency: Executed once per crop.
  - **Mask Decoder (`mobilesam_decoder.onnx`, ~23 MB)**:
    - Inputs:
      - `image_embeddings`: `(1, 256, 64, 64)` from encoder.
      - `point_coords`: `(1, N, 2)` containing user click coordinates scaled to 1024 space.
      - `point_labels`: `(1, N)` containing `1` for foreground click.
      - `mask_input`: Optional low-res prior mask tensor `(1, 1, 256, 256)`.
      - `has_mask_input`: Float flag (`0.0` or `1.0`).
      - `orig_im_size`: Source crop dimensions `(H, W)`.
    - Output: Binary / probability mask `(1, 1, H, W)` and quality score.
    - Latency: **~2 to 4 ms** on GPU, **~30 to 45 ms** on CPU.
- **Single-Object Isolation Behavior**:
  - When the user clicks an object, the decoder activates only the connected components belonging to that object.
  - Surrounding characters, props, background scenery, and dialog bubbles are assigned probability 0.0.

### 3.3 Deep Dive: BiRefNet-lite (Automatic Salient Removal)

When no point prompt is supplied by the user, the pipeline uses BiRefNet-lite for automated foreground segmentation:

- **Architecture**: Employs bilateral reference connections to extract high-frequency structural guidance alongside contextual semantics.
- **Strengths**: Excels at hair strands, sheer fabrics, intricate anime weapon contours, and semi-transparent effects that cause older U-Net architectures to fail.
- **Licensing**: Released under the permissive MIT license, making it fully compatible with commercial and open-source applications.

---

## 4. Weights Distribution & Placement

Models are stored within the pipeline's runtime asset directory:

```
pipeline/models/
├── upscalers/
│   ├── realesr-animevideov3-x4.onnx    # 3.4 MB
│   ├── realesr-general-x4v3.onnx        # 3.4 MB
│   └── span-s-x4.onnx                   # 2.4 MB
└── segmenters/
    ├── mobilesam_vit_t.onnx             # 26.6 MB
    ├── mobilesam_decoder.onnx           # 23.7 MB
    ├── birefnet-general-lite.onnx       # 105.0 MB
    └── silueta.onnx                     # 43.0 MB
```

Total baseline footprint for interactive picking and anime upscaling is **~56 MB**, fitting comfortably within lightweight desktop application standards.
