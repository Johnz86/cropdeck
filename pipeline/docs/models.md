# Model Registry

All neural models run through ONNX Runtime on the CPU. They are registered in `src/assets.rs`
with a download URL, a size, and a SHA-256 checksum, and `cropdeck-pipeline fetch` places them
under the models directory.

| Pipeline name | File | Size | Source | License |
| --- | --- | --- | --- | --- |
| `birefnet_lite` | `segmenters/birefnet-lite.onnx` | 224 MB | [onnx-community/BiRefNet_lite-ONNX](https://huggingface.co/onnx-community/BiRefNet_lite-ONNX) | MIT |
| `isnet_general` | `segmenters/isnet-general-use.onnx` | 179 MB | [rembg release v0.0.0](https://github.com/danielgatis/rembg/releases/tag/v0.0.0) | Apache 2.0 |
| `isnet_anime` | `segmenters/isnet-anime.onnx` | 176 MB | [rembg release v0.0.0](https://github.com/danielgatis/rembg/releases/tag/v0.0.0) | Apache 2.0 |
| `u2netp` | `segmenters/u2netp.onnx` | 4.6 MB | [rembg release v0.0.0](https://github.com/danielgatis/rembg/releases/tag/v0.0.0) | Apache 2.0 |
| `realesr_animevideov3_x4` | `upscalers/realesr-animevideov3-x4.onnx` | 2.5 MB | [skillsafe-ai/realesr-animevideov3](https://huggingface.co/skillsafe-ai/realesr-animevideov3) | BSD-3-Clause |
| `realesr_general_x4v3` | `upscalers/realesr-general-x4v3.onnx` | 4.9 MB | [CoderViking/realesr-general-x4v3-onnx](https://huggingface.co/CoderViking/realesr-general-x4v3-onnx) | BSD-3-Clause |
| `depth_anything_v2_small` | `depth/depth-anything-v2-small.onnx` | 99 MB | [onnx-community/depth-anything-v2-small](https://huggingface.co/onnx-community/depth-anything-v2-small) | Apache 2.0 |

Both Real-ESRGAN exports are conversions of the official
[Real-ESRGAN v0.2.5.0](https://github.com/xinntao/Real-ESRGAN/releases/tag/v0.2.5.0) weights and
document their provenance and numerical verification against PyTorch in their repositories.

## Tensor contracts

| Family | Input | Output | Preprocessing | Postprocessing |
| --- | --- | --- | --- | --- |
| BiRefNet-lite | `[1, 3, 1024, 1024]` | `[1, 1, 1024, 1024]` logits | Lanczos to 1024 square, ImageNet mean and std | Sigmoid |
| ISNet general and anime | `[1, 3, 1024, 1024]` | `[1, 1, 1024, 1024]` probabilities | Lanczos to 1024 square, ImageNet mean, unit std | Min-max stretch |
| U2-Netp | `[1, 3, 320, 320]` | `[1, 1, 320, 320]` probabilities | Lanczos to 320 square, ImageNet mean and std | Min-max stretch |
| SRVGGNetCompact | `[1, 3, H, W]` in `[0, 1]` | `[1, 3, 4H, 4W]` | None | Clamp and round to bytes |
| Depth Anything V2 | `[1, 3, H, W]`, both multiples of 14 | `[1, H, W]` relative disparity | Short side to `resolution`, ImageNet mean and std | Catmull-Rom back to source size, min-max over visible pixels |

The runtime checks every output shape and reports a mismatch as an error that names the model,
instead of reading out of range or silently producing a wrong image.

## Measured performance

Measured on an NVIDIA GB10 system with a 20 core Arm CPU using ONNX Runtime 1.28 on the CPU,
release build, first run including model loading.

| Operation | Input | Time | Peak memory |
| --- | --- | --- | --- |
| `remove_background` with `birefnet_lite` | any size, runs at 1024 square | 4.3 s | 6.8 GB |
| `remove_background` with `isnet_general` | any size | 0.75 s | 0.9 GB |
| `remove_background` with `isnet_anime` | any size | 0.72 s | 0.8 GB |
| `remove_background` with `u2netp` | any size | 0.17 s | 0.25 GB |
| `upscale` with `realesr_animevideov3_x4` | 730 x 660 | 1.3 s | 0.38 GB |
| `upscale` with `realesr_animevideov3_x4` | 284 x 1494 cutout | 1.1 s | |
| `upscale` with `realesr_general_x4v3` | 284 x 1494 cutout | 2.0 s | |
| `estimate_depth` | 2560 x 1440 | 0.74 s | |
| `transcribe` caption with Gemma 4 26B A4B | 839 x 1285 cutout | 3.7 s | served by LM Studio |

## Choosing a segmentation model

BiRefNet-lite produced the cleanest cutouts on the painted 3D concept sheets in `.test-asset`,
including open regions such as the inside of a tankard handle, and it is the default. ISNet
general is five times faster with slightly softer edges. U2-Netp is the fastest but fills
enclosed background regions. ISNet anime targets anime characters and flat cel shading. On
painterly 3D renders its own probabilities stay low, so the cutout comes out semi-transparent.

## Choosing an upscaler

`realesr_animevideov3_x4` has 16 body convolutions and suits illustrations, line art, and cel
shading. `realesr_general_x4v3` has 32 body convolutions, takes about twice as long, and suits
painterly renders and photographs.
