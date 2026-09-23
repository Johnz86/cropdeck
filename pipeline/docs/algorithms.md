# Algorithms

## Mask prediction and alpha combination

The RGB channels of the working image are resized to the model resolution with Lanczos3, packed
into a planar NCHW tensor, and normalized per channel as `(value / 255 - mean) / std`. The single
mask plane returned by the model is activated according to the model profile:

- sigmoid for logit outputs: $p = 1 / (1 + e^{-z})$
- min-max stretch for probability outputs: $p = (z - z_{min}) / (z_{max} - z_{min})$

The probabilities are quantized to bytes and resized back to the working image with Lanczos3,
which keeps soft edges soft. The result is multiplied with any existing alpha channel,
$A = A_{existing} \cdot A_{mask} / 255$, so repeated background removal never makes previously
transparent pixels visible again. Enclosed background regions are not filled, because they are
legitimate holes in objects such as handles, rings, and hilts.

## Point selection

With a `point`, the task keeps only the connected object under that point:

1. If the pixel under the point has mask value below 32, the nearest pixel at or above 32 inside
   a square of radius $\max(16, \max(W, H) / 32)$ becomes the seed. Without such a pixel the task
   fails with a "no foreground near point" error.
2. An 8-connected flood fill from the seed collects every pixel with mask value at least 32.
   The low threshold keeps the soft edge band attached to the object.
3. Selected pixels keep their soft mask value and every other pixel becomes transparent.

The flood fill visits every pixel at most once, so the selection is linear in the image size.

## Color bleed before upscaling

Fully transparent pixels usually hold background colors or zeros. A convolutional upscaler mixes
them into the visible edge, which shows up as a dark or colored halo once the alpha channel is
applied. Before upscaling an image that has transparency, the pipeline propagates edge colors
outward:

1. The first frontier is every transparent pixel with at least one visible 8-neighbor.
2. Each frontier pixel receives the rounded mean color of its already filled neighbors. Its alpha
   stays zero.
3. The unvisited neighbors of the frontier form the next frontier. The process stops after 16
   layers or when the frontier is empty.

Every pixel enters a frontier at most once, which makes the pass linear in the image size.

## Tiled super-resolution

The image is partitioned into core tiles of `tile_size` pixels. Each tile is extended by
`tile_overlap` pixels on every side, clamped to the image, and the extended tile is upscaled. Only
the upscaled core is copied into the output canvas. The scale factor is derived from the first
output tensor and must be an integer that is identical for both axes and every tile.

The receptive field of SRVGGNetCompact with 16 body convolutions reaches 18 input pixels, so the
default overlap of 24 pixels makes tiled output bit-identical to single pass inference. This was
verified on a 730 x 660 crop, where both results matched in every pixel. The working memory is
bounded by one extended tile, its 4x output tensor, and the output canvas.

The alpha channel is resized separately with Lanczos3 to the upscaled dimensions. Opaque images
skip the bleed pass and the alpha resize entirely.

## Resampling

All resizing uses `fast_image_resize`, which applies SIMD convolution and processes rows in
parallel. RGBA images are premultiplied by alpha before filtering and divided afterwards, so
transparent pixels do not bleed color into the visible ones.

| Mode | Target |
| --- | --- |
| `fit` | $s = \min(W_t / W, H_t / H)$ over the given bounds, limited to 1 unless `allow_enlarge` |
| `fill` | Center crop of the source to the target aspect ratio, then exact target size |
| `stretch` | Exact target size |

## Depth quantization

Depth Anything V2 needs input sides that are multiples of its 14 pixel patch size. The short side
is scaled to `resolution` and each side is rounded to the nearest multiple of 14. The model
returns relative disparity, where larger values are closer. The disparity plane is resized back to
the working image with Catmull-Rom filtering, normalized by the minimum and maximum over visible
pixels, and quantized to 16 bits, so near surfaces are bright. Fully transparent pixels are
written as zero, which gives cutouts a clean silhouette.

## Transcription request

The working image is fitted within `max_image_edge` pixels, encoded as PNG, and sent as a base64
data URL in an OpenAI compatible `chat/completions` request together with the prompt and an
optional system prompt. The first choice's content is trimmed and written to a text file. An empty
content, which happens when a reasoning model spends its whole budget thinking, is reported as an
error with the finish reason.
