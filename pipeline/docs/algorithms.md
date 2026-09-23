# Algorithms

## Mask prediction and alpha combination

The working image is resized to the model resolution with Lanczos3 without alpha weighting, so
colors hidden under existing transparency still reach the model unchanged. The color channels are
packed directly from the RGBA buffer into a planar NCHW tensor and normalized per channel as
`(value / 255 - mean) / std`. The single mask plane returned by the model is activated according
to the model profile:

- sigmoid for logit outputs: $p = 1 / (1 + e^{-z})$
- min-max stretch for probability outputs: $p = (z - z_{min}) / (z_{max} - z_{min})$, where an
  output without any spread keeps the whole image instead of erasing it

The probabilities are quantized to bytes and resized back to the working image with Lanczos3,
which keeps soft edges soft. The result is multiplied into the existing alpha channel in place,
$A = A_{existing} \cdot A_{mask} / 255$, so repeated background removal never makes previously
transparent pixels visible again and the color channels are never copied. Enclosed background regions are not filled, because they are
legitimate holes in objects such as handles, rings, and hilts.

## Point selection

With a `point`, the task keeps only the connected object under that point. The selection runs on
the mask at model resolution, before it is resized to the working image, which keeps the cost at
about one million pixels regardless of the sheet size. The point is scaled into model coordinates
as $x_m = \lfloor x \cdot S / W \rfloor$ and $y_m = \lfloor y \cdot S / H \rfloor$ for model side $S$.

1. If the mask value under the point is below 32, the nearest pixel at or above 32 inside a
   square of radius $\max(16, S / 32)$ becomes the seed. Without such a pixel the task fails with a
   "no foreground near point" error that names the original point.
2. An 8-connected flood fill from the seed collects every pixel with mask value at least 32.
   The low threshold keeps the soft edge band attached to the object.
3. Selected pixels keep their soft mask value and every other pixel becomes transparent.

After the mask is resized to the working image, coverage below 8 of 255 is set to zero. Resampling
spreads a faint tail of one to seven levels around every edge, which is invisible but would carry
background color and make `trim` keep up to fifteen extra pixels on each side. On the test sheets
the point selection at model resolution matches the earlier full resolution selection with an
IoU of at least 0.999.

The flood fill visits every pixel at most once, so the selection is linear in the mask size.

## Color bleed before upscaling

Fully transparent pixels usually hold background colors or zeros. A convolutional upscaler mixes
them into the visible edge, which shows up as a dark or colored halo once the alpha channel is
applied. Before upscaling an image that has transparency, the pipeline propagates edge colors
outward:

1. The first frontier is every transparent pixel with at least one visible 8-neighbor, found with
   a parallel scan.
2. Each frontier pixel receives the rounded mean color of its already filled neighbors. Its alpha
   stays zero.
3. The unvisited neighbors of the frontier form the next frontier. The process stops when the
   frontier is empty or after as many layers as the model's default tile overlap, 24 for
   animevideov3 and 40 for general-x4v3, which covers the distance from which the network can
   pull a color into a visible pixel.

A single byte per pixel tracks whether it is empty, queued, or filled, and every pixel enters a
frontier at most once, which makes the pass linear in the image size. The colors of one layer are
computed in parallel.

## Tiled super-resolution

The image is partitioned into core tiles of `tile_size` pixels. Each tile is extended by
`tile_overlap` pixels on every side, clamped to the image, and its tensor is packed straight from
the RGBA source without an intermediate crop. Only the upscaled core is written into a single
RGBA output canvas, with alpha set to opaque. The scale factor is derived from the first output
tensor and must be an integer that is identical for both axes and every tile, and the canvas size
is checked against the pixel limit before it is allocated.

A tile is seamless when the overlap covers the receptive field, which for SRVGGNetCompact equals
its number of 3x3 convolutions. `realesr-animevideov3` has 18 of them and defaults to an overlap
of 24 pixels, while `realesr-general-x4v3` has 34 and defaults to 40. On Real-ESRGAN's
`OST_009.png` sample with 128 pixel tiles, both defaults match single pass ONNX Runtime output
within one level of rounding, while the general model with the old 24 pixel overlap still showed
seam differences of up to two levels. The working memory is bounded by one extended tile, its 4x
output tensor, and the output canvas.

For images with transparency the alpha plane is resized separately with Lanczos3 and written into
the canvas in place. Opaque images skip the bleed pass and the alpha resize entirely.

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
is scaled to `resolution`, the long side is limited to four times `resolution` so that extreme
strips such as 10000 x 10 stay within a bounded tensor, and each side is rounded to the nearest
multiple of 14. The model
returns relative disparity, where larger values are closer. The disparity plane is resized back to
the working image with Catmull-Rom filtering, normalized by the minimum and maximum over visible
pixels, and quantized to 16 bits, so near surfaces are bright. Fully transparent pixels are
written as zero, which gives cutouts a clean silhouette.

## Transcription request

The working image is fitted within `max_image_edge` pixels, flattened onto white, encoded as JPEG
at quality 92, and sent as a base64 data URL. Flattening makes the result independent of how the
server treats alpha, since many vision runtimes drop the alpha channel and would otherwise show
the hidden background colors or a black silhouette. The URL goes into an OpenAI compatible
`chat/completions` request together with the prompt and an optional system prompt. The first
choice's content is trimmed and written to a text file. An empty content, which happens when a
reasoning model spends its whole budget thinking, is reported as an error with the finish reason.
