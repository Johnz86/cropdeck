# Algorithmic & Mathematical Specifications

## 1. Overview

This document provides formal specifications for the core algorithmic modules in the pipeline:
1. **Alpha Dilation (Color Bleed Pre-Pass)**
2. **Seam-Blended Tiled Inference**
3. **Point-Prompt Coordinate Transformation**
4. **Alpha Mask Refinement & Anti-Aliasing**
5. **Target Tier Resampling & Quantization**

---

## 2. Alpha Dilation (Fringe Prevention)

### 2.1 The Problem: Convolutional Boundary Bleed

A standard PNG with transparency stores pixel channels as `(R, G, B, A)`. When an image editing tool exports a cutout, it frequently sets `R = G = B = 0` whenever `A = 0`.

During neural super-resolution, each output pixel is a weighted sum over an $N \times N$ neighborhood:

$$I_{out}(x, y) = \sum_{i,j} W_{ij} \cdot I_{in}(x + i, y + j)$$

When the kernel straddles an object boundary, pixels with $A > 0$ are convolved with adjacent black pixels $(0, 0, 0, 0)$. This introduces a persistent dark halo along anti-aliased edges upon alpha recomposition.

### 2.2 The Solution: Boundary Color Propagation

Before passing RGB channels to the neural network, all pixels with $A(x, y) = 0$ must have their RGB values populated with the color of the nearest boundary pixel with $A > 0$, while preserving their zero-alpha status.

The pipeline applies an iterative propagation algorithm:

1. Identify boundary pixels:
   $$\mathcal{B} = \{ (x, y) \mid A(x, y) = 0 \land \exists (u, v) \in \mathcal{N}_8(x, y) \text{ such that } A(u, v) > 0 \}$$
2. For each pixel $(x, y) \in \mathcal{B}$, assign its RGB channels as the weighted average of its opaque neighbors:
   $$\mathbf{C}(x, y) = \frac{\sum_{(u, v) \in \mathcal{N}_8(x,y), A(u,v) > 0} A(u, v) \cdot \mathbf{C}(u, v)}{\sum_{(u, v) \in \mathcal{N}_8(x,y), A(u,v) > 0} A(u, v)}$$
3. Repeat for $k$ iterations (typically $k = 8$ to $16$), establishing an RGB buffer zone wider than the neural network's effective receptive field.

---

## 3. Seam-Blended Tiled Inference

### 3.1 Tile Decomposition & Overlap Geometry

Given an input image of dimensions $W \times H$, a target tile size $T$ (e.g. 512), and an edge padding margin $P$ (e.g. 32):

- **Effective Step Size**: $S = T - 2P$.
- **Number of Horizontal Tiles**: $N_x = \lceil \frac{W}{S} \rceil$.
- **Number of Vertical Tiles**: $N_y = \lceil \frac{H}{S} \rceil$.

For tile $(i, j)$ where $0 \le i < N_x$ and $0 \le j < N_y$:
- Core window: $[x_{start}, x_{end}] = [i \cdot S, \min(W, (i + 1) \cdot S)]$.
- Padded window: $[x_1, x_2] = [\max(0, x_{start} - P), \min(W, x_{end} + P)]$.

### 3.2 Overlap Blending (Cosine Cross-Fade Window)

To eliminate boundary discontinuities between adjacent tiles, overlapping regions are combined using a smooth cross-fade window $w(d) \in [0, 1]$ over distance $D = 2P$:

$$w(d) = \frac{1}{2} \left( 1 - \cos\left( \frac{\pi \cdot d}{D} \right) \right)$$

For a 2D tile, the composite weight at pixel $(u, v)$ relative to the tile center is:

$$W_{tile}(u, v) = w_x(u) \cdot w_y(v)$$

Accumulating into a global output buffer $\mathcal{O}$ and weight map $\mathcal{M}$:

$$\mathcal{O}(x, y) \leftarrow \mathcal{O}(x, y) + W_{tile}(u, v) \cdot I_{upscaled}(u, v)$$
$$\mathcal{M}(x, y) \leftarrow \mathcal{M}(x, y) + W_{tile}(u, v)$$

Final pixel value:

$$I_{final}(x, y) = \frac{\mathcal{O}(x, y)}{\mathcal{M}(x, y)}$$

---

## 4. Point-Prompt Coordinate Transformation (MobileSAM)

MobileSAM requires input images to be transformed to a fixed square resolution of $1024 \times 1024$ preserving the original aspect ratio with zero-padding on the right and bottom edges.

### 4.1 Coordinate Mapping Equations

Given a crop with dimensions $(W_{crop}, H_{crop})$ and click coordinate $(x_{click}, y_{click})$:

1. Determine uniform scaling factor:
   $$\sigma = \frac{1024}{\max(W_{crop}, H_{crop})}$$
2. Compute transformed dimensions:
   $$W_{scaled} = \text{round}(W_{crop} \cdot \sigma), \quad H_{scaled} = \text{round}(H_{crop} \cdot \sigma)$$
3. Map click coordinates into model input space:
   $$x_{model} = x_{click} \cdot \sigma, \quad y_{model} = y_{click} \cdot \sigma$$
4. Pass $[x_{model}, y_{model}]$ to the mask decoder.
5. Invert the scaling on the resulting probability mask to restore source crop coordinates $(W_{crop}, H_{crop})$.

---

## 5. Alpha Mask Refinement & Anti-Aliasing

Raw neural masks produce binary logits $z(x, y)$. Converting logits to a production alpha channel requires refinement:

1. **Sigmoid Normalization**:
   $$p(x, y) = \frac{1}{1 + e^{-z(x, y)}}$$
2. **Dynamic Thresholding**:
   - Background cutoff: $p < \tau_{low} = 0.35 \implies A = 0$
   - Foreground certainty: $p > \tau_{high} = 0.65 \implies A = 255$
   - Transition band: $\tau_{low} \le p \le \tau_{high} \implies$ smooth-step interpolation:
     $$t = \frac{p - \tau_{low}}{\tau_{high} - \tau_{low}}, \quad A = \text{round}(255 \cdot (3t^2 - 2t^3))$$
3. **Small Island Removal**: Apply morphological opening or connected-component area thresholding to eliminate stray background noise droplets smaller than 64 contiguous pixels.

---

## 6. Target Tier Fitting & Resampling

The neural super-resolution model performs fixed 4x enlargement. CropDeck's UI allows users to select authoritative generation tiers (XS through XXL, e.g. longest edge 512, 768, 1024, 1536, 2048, 2560):

1. The 4x super-resolved image has dimensions $(4 \cdot W_{crop}, 4 \cdot H_{crop})$.
2. If the user requested target dimensions $(W_{target}, H_{target})$:
   - Compute scale factor $s = \min\left( \frac{W_{target}}{4 \cdot W_{crop}}, \frac{H_{target}}{4 \cdot H_{crop}} \right)$.
   - Apply high-order **Lanczos3 resampling** on both the RGB and Alpha channels.
3. If no target dimensions are specified, the full 4x super-resolved asset is preserved.
