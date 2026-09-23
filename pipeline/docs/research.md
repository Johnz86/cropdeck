# Model Research, September 2026

This document surveys current models for every task that the pipeline runs or that the
[roadmap](roadmap.md) plans. The goal is the strongest method in each area that still runs on
modest hardware, and each is compared with what the [registry](models.md) uses today. Sizes are
decimal megabytes, as in the registry. Every model
named here was checked against a page that was fetched during the research, and that page is cited
in the table. Claims that could not be confirmed are marked unverified, and the last section
collects them. Quality claims come from the authors unless stated otherwise. None of these models
has yet passed the reference validation that the current registry went through.

The research assumes the current deployment constraints. Inference runs through ONNX Runtime on
the CPU, and the development machine is an aarch64 GB10 with no prebuilt CUDA runtime for `ort`.
Windows x64 can use DirectML and Linux x64 can use CUDA. The local LM Studio server on port 8000
provides the OpenAI compatible vision endpoint that `transcribe` already uses.

## Verdict terms

| Verdict | Meaning |
| --- | --- |
| Yes | Runs on the CPU in seconds per image with a model file below about 500 MB |
| Moderate | Runs on the CPU but is several times slower or larger than the current default |
| GPU only | Practical only with a GPU execution provider or unified memory |
| Excluded | Usable technically, but the license rules it out for a commercial tool |
| Watch | Promising, but weights, exports, or licenses are not ready |

Licenses are summarized from the cited pages. CC BY-NC, CC BY-NC-SA, NTU S-Lab, Apple AMLR, and
research-only licenses forbid commercial use. AGPL-3.0 and GPL-3.0 impose copyleft obligations.
Meta's DINOv3 and SAM licenses allow commercial use but add use restrictions and redistribution
terms, so they need a legal read before bundling.

## 1. Background removal and matting

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| BiRefNet_lite (current default) | 2024 | 44.4M, ONNX 224 MB fp32, 115 MB fp16 | MIT | ONNX | Yes | [onnx-community](https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/tree/main/onnx) |
| BiRefNet_lite-2K | 2024-09 | 44.4M, trained at 2560 x 1440 | MIT | PyTorch, no ONNX found | Yes after export | [HF](https://huggingface.co/ZhengPeng7/BiRefNet_lite-2K), [GitHub](https://github.com/ZhengPeng7/BiRefNet) |
| BiRefNet_dynamic | 2025-03-31 | 0.2B, any input from 256 to 2304 px | MIT | PyTorch, no ONNX found | Moderate | [HF](https://huggingface.co/ZhengPeng7/BiRefNet_dynamic) |
| BiRefNet_HR general | 2025-02-01 | 0.2B at 2048, ONNX 1.02 GB | MIT | ONNX in the rembg release | GPU only | [rembg v0.0.0 assets](https://github.com/danielgatis/rembg/releases/expanded_assets/v0.0.0) |
| BiRefNet_HR-matting | 2025-02-12 | 0.2B at 2048, ONNX 1.02 GB | MIT | ONNX in the rembg release | GPU only | [HF](https://huggingface.co/ZhengPeng7/BiRefNet_HR-matting), [rembg v0.0.0 assets](https://github.com/danielgatis/rembg/releases/expanded_assets/v0.0.0) |
| BiRefNet-matting | 2024-10-06 | 0.2B, ONNX about 897 MB | MIT | Third party ONNX, `deform_conv2d` replaced by `grid_sample` | GPU only | [emrikol ONNX](https://huggingface.co/emrikol/birefnet-matting-onnx) |
| ToonOut | 2025-09 (arXiv) | Full BiRefNet fine-tune, 885 MB `.pth` | MIT weights, CC BY 4.0 dataset | PyTorch, needs export | Moderate | [HF](https://huggingface.co/joelseytre/toonout), [arXiv 2509.06839](https://arxiv.org/abs/2509.06839) |
| BEN2 Base | 2025-01 | 94.6M, ONNX 223 MB | MIT for Base, the full model is paid API only | ONNX | Yes | [HF](https://huggingface.co/PramaLLC/BEN2/tree/main) |
| FeyNoBg | 2026-07-21 | 263M | Apache 2.0 per card | Safetensors, no ONNX found | GPU only | [Blog](https://usefeyn.com/blog/feynobg/), [HF](https://huggingface.co/feyninc/FeyNobg) |
| withoutBG Snap | Unverified | About 140 MB over three ONNX stages | Apache 2.0 | ONNX | Yes, unbenchmarked | [HF](https://huggingface.co/withoutbg/snap) |
| withoutBG open weights | Unverified | ONNX about 455 MB at fixed 448 x 448, DINOv3 ConvNeXt backbone | Apache 2.0 per card, backbone license unchecked | ONNX | Moderate | [HF](https://huggingface.co/withoutbg/withoutbg-openweights-onnx) |
| ViTMatte small (trimap refiner) | 2023-05 | 25.8M, ONNX 114 MB | Apache 2.0 | ONNX in the rembg release | Yes | [HF](https://huggingface.co/hustvl/vitmatte-small-composition-1k), [rembg v0.0.0 assets](https://github.com/danielgatis/rembg/releases/expanded_assets/v0.0.0) |
| RMBG-2.0 | Unverified | 0.2B, ONNX 977 MB | CC BY-NC 4.0 | ONNX | Excluded | [HF](https://huggingface.co/briaai/RMBG-2.0) |
| ZIM | 2024-11, ICCV 2025 | ViT-B and ViT-L | CC BY-NC 4.0 | No hosted ONNX found | Excluded | [GitHub](https://github.com/naver-ai/ZIM) |
| SDMatte | 2025-08 | Stable Diffusion 2 based | OpenRAIL++ | Safetensors | GPU only | [HF](https://huggingface.co/1038lab/SDMatte) |
| MatAnyone 2 | 2025-12, CVPR 2026 | Unverified | NTU S-Lab 1.0 | PyTorch, video only | Excluded | [GitHub](https://github.com/pq-yang/MatAnyone2) |

BiRefNet_lite stays the right default. No newer model of similar size clearly beats it with an
official ONNX file, and the 2025 and 2026 BiRefNet releases (HR, HR-matting, dynamic) and FeyNoBg,
the newest accuracy leader, are all full-size networks at 0.2B parameters or more. BEN2 Base is the
one new MIT model of comparable size with an official ONNX file, so it is worth registering as a
second general model and comparing on the test sheets. For hair, smoke, glows, and glass, the
roadmap's `refine_matte` with ViTMatte small remains the lowest-cost route. BiRefNet_HR-matting is the strongest trimap-free MIT
matting model and is the choice for GPU deployments. ToonOut is the only anime-specific BiRefNet
fine-tune, reporting anime pixel accuracy rising from 95.3 to 99.5 percent, and it would need a
PyTorch to ONNX export. RMBG-2.0, ZIM, and MatAnyone 2 are excluded by their licenses.

## 2. Promptable and interactive segmentation

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| MobileSAM (roadmap pick) | 2023-06 | 9.66M total, 5M encoder | Apache 2.0 | ONNX | Yes, superseded | [GitHub](https://github.com/ChaoningZhang/MobileSAM) |
| SAM 2.1 Tiny and Small | 2024-09-29 | 38.9M and 46M, zipped ONNX bundles 117 MB and 143 MB | Apache 2.0 | ONNX encoder and decoder | Yes | [GitHub](https://github.com/facebookresearch/sam2), [ONNX](https://huggingface.co/vietanhdev/segment-anything-2.1-onnx-models) |
| SAM 3 | 2025-11-19 | 848M, ONNX about 3.7 GB in total | SAM License, commercial use with restrictions | ONNX (community) with text, point, and box prompts | GPU only | [GitHub](https://github.com/facebookresearch/sam3), [License](https://github.com/facebookresearch/sam3/blob/main/LICENSE), [ONNX](https://huggingface.co/vietanhdev/segment-anything-3-onnx-models), [ONNX tree](https://huggingface.co/wkentaro/sam3-onnx-models/tree/main) |
| SAM 3.1 Object Multiplex | 2026-03-27 | Same family | SAM License | PyTorch | Not relevant, a video tracking gain | [HF](https://huggingface.co/facebook/sam3.1) |
| EfficientSAM3 RV-M and TV-M | 2026-06-11 | 92.7M and 95.3M | Apache 2.0 code, weights distilled from SAM 3 | ONNX promised, no files found | Watch | [GitHub](https://github.com/SimonZeng7108/efficientsam3), [HF](https://huggingface.co/Simon7108528/EfficientSAM3), [arXiv 2511.15833](https://arxiv.org/abs/2511.15833) |
| EdgeTAM | 2025-01-13 | Unverified | Apache 2.0 | PyTorch | Yes, video oriented | [HF](https://huggingface.co/facebook/EdgeTAM) |
| EfficientTAM | 2024-12 | Unverified | Apache 2.0 | ONNX export code, no hosted files found | Yes after export | [GitHub](https://github.com/yformer/EfficientTAM) |
| Light HQ-SAM | 2023-06 | About 40 MB | Apache 2.0 | ONNX export | Yes | [GitHub](https://github.com/SysCV/sam-hq) |
| EdgeSAM | 2023-12 | 9.6M | NTU S-Lab 1.0 | ONNX | Excluded | [GitHub](https://github.com/chongzhou96/EdgeSAM) |
| EfficientSAM | 2023-12-11 | Unverified | Apache 2.0 | ONNX | Yes, dated | [GitHub](https://github.com/yformer/EfficientSAM) |

SAM 2.1 Tiny or Small should replace MobileSAM in the `segment_prompt` roadmap entry. It keeps the
same design of one encoder pass per image and one cheap decoder pass per point or box prompt, it is
Apache 2.0, and prebuilt zipped ONNX bundles of 117 MB and 143 MB exist. True text prompts such as
"sword", which return every instance of a concept, are only available today from full SAM 3. It
runs through community ONNX exports of about 3.7 GB, which is feasible but slow on the GB10 CPU,
and its license allows commercial use with use restrictions. EfficientSAM3 distils SAM 3's concept
segmentation into models of about 90M parameters with near-SAM 3 accuracy (53.8 against 54.1
CG_F1 on SA-Co/Gold for its LiteText variant), and it should be adopted once ONNX files and a clear
weight license appear. EdgeSAM is excluded by its non-commercial license.

## 3. Splitting a sheet into separate objects

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| Connected components (roadmap) | Not applicable | No model | Not applicable | Pure Rust on the existing mask | Yes | [Roadmap](roadmap.md) |
| Gemma 4 grounding | 2026-04-02 | Loaded 26B A4B model | Apache 2.0 | VLM endpoint, JSON `box_2d` as `[y1, x1, y2, x2]` over 1000 | Yes, no new model | [HF blog](https://huggingface.co/blog/gemma4), [Google docs](https://ai.google.dev/gemma/docs/capabilities/vision/image) |
| Qwen3.6-35B-A3B grounding | 2026-04 | 35B total, 3B active | Apache 2.0 | VLM endpoint | Yes, no new model | [HF](https://huggingface.co/Qwen/Qwen3.6-35B-A3B) |
| Qwen3-VL grounding format | 2025 | Not applicable | Apache 2.0 | `bbox_2d` as `[x1, y1, x2, y2]` over 1000 | Not applicable | [ms-swift guide](https://swift.readthedocs.io/en/v3.9/BestPractices/Qwen3-VL-Best-Practice.html) |
| LLMDet Tiny | 2025-01-31, CVPR 2025 | 0.2B | Apache 2.0 | Transformers as MMGroundingDino, needs ONNX export | Yes after export | [GitHub](https://github.com/iSEE-Laboratory/LLMDet), [HF](https://huggingface.co/iSEE-Laboratory/llmdet_tiny) |
| Grounding DINO Tiny | 2023 | 0.2B, ONNX 719 MB fp32, 360 MB fp16 | Unverified | ONNX | Moderate | [HF](https://huggingface.co/IDEA-Research/grounding-dino-tiny), [ONNX](https://huggingface.co/onnx-community/grounding-dino-tiny-ONNX/tree/ff690b0a8050566c290287545bd059350f3e9096/onnx) |
| Florence-2 base and large | 2024, month unverified | 0.23B and 0.77B | MIT | ONNX | Yes | [HF](https://huggingface.co/microsoft/Florence-2-base), [ONNX](https://huggingface.co/onnx-community/Florence-2-base-ft) |
| OWLv2 base | 2023-06 | 0.2B | Apache 2.0 | ONNX exports unverified | Yes, dated | [HF](https://huggingface.co/google/owlv2-base-patch16-ensemble) |
| YOLOE-26 | 2026-01 | 3.9M to 55.2M, masks and a prompt-free mode | AGPL-3.0 or enterprise | ONNX with classes baked in | Excluded for a non-copyleft tool | [Ultralytics docs](https://docs.ultralytics.com/models/yoloe) |
| YOLOE (THU) | 2025-03 | 10M to 50M | AGPL-3.0 | PyTorch and ONNX | Excluded for a non-copyleft tool | [GitHub](https://github.com/THU-MIG/yoloe), [arXiv 2503.07465](https://arxiv.org/abs/2503.07465) |
| YOLO-World v2.1 | 2025-02-08 | Unverified | GPL-3.0 | ONNX | Excluded for a non-copyleft tool | [GitHub](https://github.com/AILab-CVC/YOLO-World) |
| OV-DEIM | 2026-03 (arXiv) | Unverified | Unverified | Unverified | Watch | [arXiv 2603.07022](https://arxiv.org/abs/2603.07022) |
| Rex-Omni | 2025-10-15 | 3B | IDEA License on top of the Qwen research license | PyTorch | Excluded | [GitHub](https://github.com/IDEA-Research/Rex-Omni) |
| Moondream 3.1 | 2026 | 9B total, 2B active | Moondream Model License, commercial terms unclear | Own runtime | Excluded until clarified | [HF](https://huggingface.co/moondream/moondream3.1-9B-A2B) |
| RF-DETR | 2026-01 (segmentation) | Nano to Large | Apache 2.0, XL and 2XL under PML 1.0 | ONNX | Closed vocabulary, needs fine-tuning | [GitHub](https://github.com/roboflow/rf-detr) |

Connected components of the existing mask should remain the default for `split_objects`, because
props on concept sheets are usually separated by background, and it needs no model. For touching
objects or when objects should be named, the recommended route follows the user's preference for
the VLM endpoint. The loaded VLM returns a JSON list of labeled boxes, constrained by a JSON
schema, and each box then prompts SAM 2.1 Tiny for a mask. This needs no detector at all, and it
gives labels that can name the output files. Qwen3.6-35B-A3B reports RefCOCO 92.0 on its card, and
Gemma 4 emits boxes natively, but the two use different coordinate orders, so the parser must be
model aware. When a local detector is required without the LLM, Grounding DINO Tiny has a ready
ONNX export and LLMDet Tiny is the stronger Apache 2.0 option once exported. The YOLOE and
YOLO-World families are strong and small but copyleft, and Rex-Omni and Moondream are excluded by
their licenses.

## 4. Super-resolution

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| realesr-animevideov3 (current default) | 2022 | ONNX 2.5 MB | BSD-3-Clause | ONNX | Yes | [Models](models.md) |
| 4xHFA2k_ludvae_realplksr_dysample | 2024-07-13 | ONNX 30.3 MB fp32, RealPLKSR | CC BY 4.0 | ONNX | Yes, about 12 times the file size | [OpenModelDB entry](https://github.com/OpenModelDB/open-model-database/blob/main/data/models/4x-HFA2k-ludvae-realplksr-dysample.json), [Release](https://github.com/Phhofm/models/releases/tag/4xHFA2k_ludvae_realplksr_dysample) |
| 4x-UltraSharpV2 Lite | 2025-05-23 | ONNX 29.9 MB fp32, 15.3 MB fp16, RealPLKSR | CC BY-NC-SA 4.0 | ONNX | Excluded as a default | [HF](https://huggingface.co/Kim2091/UltraSharpV2/tree/main) |
| 4x-UltraSharpV2 | 2025-05-23 | ONNX 51.8 MB, DAT2 | CC BY-NC-SA 4.0 | ONNX | Excluded as a default, heavy | [HF](https://huggingface.co/Kim2091/UltraSharpV2/tree/main) |
| 2x-AnimeSharpV4 and V4-Fast-RCAN-PU | 2025-01-07 | ONNX about 31 MB fp16, RCAN | CC BY-NC-SA 4.0 | ONNX | Excluded as a default | [Release](https://github.com/Kim2091/Kim2091-Models/releases/tag/2x-AnimeSharpV4) |
| 2x-Fallin-Soft and Strong | 2025-09-14 | ONNX 2.9 MB fp16, 5.7 MB fp32, Real-CUGAN | CC BY 4.0 | ONNX | Yes | [OpenModelDB entry](https://github.com/OpenModelDB/open-model-database/blob/main/data/models/2x-Fallin-Soft.json), [Releases](https://github.com/renarchi/Re-SISR/releases) |
| 2x-Adore | 2026-04-11 | ONNX 5.7 MB, Real-CUGAN | CC BY-NC-SA 4.0 | ONNX | Excluded as a default | [OpenModelDB entry](https://github.com/OpenModelDB/open-model-database/blob/main/data/models/2x-Adore.json) |
| 2x-ModernSpanimationV1 | 2024-04-07 | ONNX about 1.5 MB, SPAN | MIT | ONNX | Yes | [OpenModelDB entry](https://github.com/OpenModelDB/open-model-database/blob/main/data/models/2x-ModernSpanimationV1.json) |
| 4x-Drawimation-compact | 2024-02-04 | 2.5 MB `.pth`, same shape as animevideov3 | CC BY-SA 4.0 | PyTorch, exportable through spandrel | Yes after export | [OpenModelDB entry](https://github.com/OpenModelDB/open-model-database/blob/main/data/models/4x-Drawimation-compact.json) |
| Real-CUGAN | 2022 | Unverified | MIT | PyTorch and NCNN, no official ONNX | Yes after export | [GitHub](https://github.com/bilibili/ailab/tree/main/Real-CUGAN) |
| APISR | 2024, CVPR | Unverified | GPL-3.0 with an academic use disclaimer | PyTorch | Excluded | [GitHub](https://github.com/Kiteretsu77/APISR) |
| NTIRE 2025 ESR winners (EMSR, SPANF) | 2025-04 | 0.131M to 0.172M | MIT repository | PyTorch, bicubic PSNR models | Not a drop-in | [Report](https://arxiv.org/html/2504.10686v1), [GitHub](https://github.com/Amazingren/NTIRE2025_ESR) |
| NTIRE 2026 ESR winner SPANV2 | 2026-04 | 0.139M | Unverified, weights promised later | Custom fused CUDA kernel | Watch | [Report](https://arxiv.org/html/2604.03198), [GitHub](https://github.com/Amazingren/NTIRE2026_ESR) |
| ESC | 2025, ICCV | Unverified | MIT | PyTorch with Flash Attention, ONNX unverified | Watch | [arXiv 2503.06671](https://arxiv.org/abs/2503.06671), [GitHub](https://github.com/dslisleedh/ESC) |

No 2025 or 2026 4x anime model at the size of SRVGGNetCompact was found that clearly beats
realesr-animevideov3, so it should stay the compact default. The winners of the NTIRE 2025 and
2026 efficient super-resolution challenges are all SPAN derivatives of about 0.14M parameters
trained for PSNR on bicubic downscales. They are useful as architectures but not as models for
real anime degradations. Community work in 2025 and 2026 has largely moved to 2x models. The
recommended additions are `4xHFA2k_ludvae_realplksr_dysample` as a stronger 4x anime tier, since it
is CC BY 4.0 with a 30 MB ONNX file, and `2x-Fallin-Soft` for the roadmap's 2x tier, since it is CC
BY 4.0 at 3 to 6 MB. 4x-UltraSharpV2 Lite and 2x-AnimeSharpV4 look strongest for illustration by
their authors' accounts, but they are CC BY-NC-SA 4.0 and can only be optional user downloads.
Every quality claim in this section comes from the model authors and needs checking on CropDeck's
material.

## 5. Downscaling

| Method | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| Lanczos3 in sRGB (current) | Not applicable | No model | Not applicable | `fast_image_resize` | Yes | [Algorithms](algorithms.md) |
| Lanczos3 in linear light | Not applicable | No model | MIT or Apache 2.0 crate | `fast_image_resize` `create_srgb_mapper` with U8x4 to U16x4 mapping | Yes | [docs.rs](https://docs.rs/fast_image_resize/latest/fast_image_resize/struct.PixelComponentMapper.html), [Gamma error](https://www.ericbrasseur.org/gamma.html) |
| Mitchell in linear light | Not applicable | No model | Same crate | `FilterType::Mitchell` | Yes | [docs.rs](https://docs.rs/fast_image_resize/latest/fast_image_resize/enum.FilterType.html), [ImageMagick filter guide](https://usage.imagemagick.org/filter/nicolas/) |
| CAR learned downscaler | 2019 | Unverified | Unverified | PyTorch | Not worthwhile | [arXiv 1907.12904](https://arxiv.org/abs/1907.12904) |
| LSID learned downscaler | 2025-10 (arXiv) | Unverified | Unverified | No code mentioned | Not worthwhile | [arXiv 2510.24334](https://arxiv.org/abs/2510.24334) |

Lanczos3 is sufficient, but it should run in linear light. Filtering gamma-encoded sRGB values
darkens fine bright detail and shifts colors, and the ImageMagick guidance states that downsampling
should almost always be done in linear light. The crate the pipeline already uses supports this
directly. `create_srgb_mapper` maps sRGB bytes to linear 16-bit values without touching alpha, so
the resize becomes linearize, premultiply, filter, unpremultiply, and re-encode. Mitchell is worth
exposing as an option because it rings less around hard line art and flat cel shading. No learned
downscaler targets illustrations, so none is worth adding.

## 6. Monocular depth and normals

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| Depth Anything V2 Small (current) | 2024 | 24.8M, ONNX 99 MB | Apache 2.0, Base and larger are CC BY-NC 4.0 | ONNX | Yes | [GitHub](https://github.com/DepthAnything/Depth-Anything-V2) |
| Depth Anything 3 Small | 2025-11-14 | Card says 0.08B, weights 137 MB, ONNX 105 MB | Apache 2.0 | ONNX (community, no model card) | Yes | [GitHub](https://github.com/ByteDance-Seed/Depth-Anything-3), [HF](https://huggingface.co/depth-anything/DA3-SMALL/tree/main), [ONNX](https://huggingface.co/onnx-community/depth-anything-v3-small/tree/main/onnx), [arXiv 2511.10647](https://arxiv.org/abs/2511.10647) |
| Depth Anything 3 Mono Large | 2025-11-14 | 0.35B | Apache 2.0 | PyTorch | GPU only | [HF](https://huggingface.co/depth-anything/DA3MONO-LARGE) |
| Depth Anything 3 Large 1.1 and Giant 1.1 | 2025-11 | 0.35B and 1.15B | CC BY-NC 4.0 | PyTorch | Excluded | [GitHub](https://github.com/ByteDance-Seed/Depth-Anything-3) |
| MoGe-2 ViT-S normal | 2025-07 | 35M, official ONNX 141 MB | MIT | ONNX with `points`, `normal`, `mask`, `metric_scale` outputs | Yes | [GitHub](https://github.com/microsoft/MoGe), [ONNX guide](https://raw.githubusercontent.com/microsoft/MoGe/main/docs/onnx.md), [ONNX](https://huggingface.co/Ruicheng/moge-2-vits-normal-onnx/tree/main) |
| MoGe-2 ViT-B and ViT-L normal | 2025-07 | 104M and 331M | MIT | ONNX | Moderate and GPU only | [GitHub](https://github.com/microsoft/MoGe) |
| MoGe-3 ViT-L | 2026-08-18 | 370M | MIT per card | PyTorch, no ONNX found | GPU only, too new | [HF](https://huggingface.co/Ruicheng/moge-3-vitl) |
| Metric3D v2 ViT-S | 2024 | ONNX 151 MB fp32, 75.8 MB fp16 | BSD-2-Clause code, CC0 on the export | ONNX | Yes, older | [GitHub](https://github.com/YvanYin/Metric3D), [ONNX](https://huggingface.co/onnx-community/metric3d-vit-small/tree/main/onnx) |
| UniDepthV2 | 2025-02-28 | ViT-S to ViT-L | CC BY-NC 4.0 | ONNX | Excluded | [GitHub](https://github.com/lpiccinelli-eth/UniDepth) |
| Depth Pro | 2024-10-02 | Unverified | Apple AMLR, research only | PyTorch | Excluded | [HF](https://huggingface.co/apple/DepthPro) |
| Video Depth Anything Small | 2025-01 | 28.4M | Apache 2.0, larger sizes CC BY-NC | PyTorch | Not relevant for stills | [GitHub](https://github.com/DepthAnything/Video-Depth-Anything) |
| Marigold depth and normals v1-1 | 2025-05 | 0.9B, 1 to 50 diffusion steps | CreativeML Open RAIL++-M | Diffusers | GPU only | [HF](https://huggingface.co/prs-eth/marigold-normals-v1-1) |
| Lotus | 2024-09, normals v1-1 2025-01 | Stable Diffusion sized | Apache 2.0 | PyTorch | GPU only | [GitHub](https://github.com/EnVision-Research/Lotus) |
| StableNormal and YOSO-normal | 2024 | Diffusion sized | Apache 2.0 | Diffusers | GPU only | [GitHub](https://github.com/Stable-X/StableNormal) |
| DSINE | 2024 | Unverified | Imperial College academic licence, non-commercial | PyTorch | Excluded | [License](https://github.com/baegwangbin/DSINE/blob/main/LICENSE) |
| Sapiens normal 0.3B | 2024 | 0.336B, humans only | CC BY-NC 4.0 | PyTorch | Excluded | [HF](https://huggingface.co/facebook/sapiens-normal-0.3b) |
| Sapiens2 | 2026-04-24 | 0.1B to 5B, humans only | Custom Sapiens2 License with use prohibitions | PyTorch | Needs legal review | [GitHub](https://github.com/facebookresearch/sapiens2) |

Depth Anything 3 answers the question of a V3. Its Small model is Apache 2.0, about the size of the
current model, and the authors state that it significantly outperforms Depth Anything V2 on
monocular depth. A community ONNX export of 105 MB exists but has no model card, so its outputs and
numerical agreement with PyTorch must be checked before it replaces `depth_anything_v2_small`. The
card's 0.08B parameter count also disagrees with the 137 MB weight file, which suggests about 34M
parameters at fp32. For normals, MoGe-2 ViT-S normal is the recommended model. It is MIT, has 35M
parameters, ships an official 141 MB ONNX file, and returns normals, a metric point map, and a
validity mask in one pass. That is better than the roadmap's Sobel normals from disparity, which
should stay as the model-free fallback. Its focal length and shift recovery is not part of the
graph and would have to be reimplemented. The diffusion estimators are not low-resource, and
UniDepthV2, Depth Pro, DSINE, and Sapiens are excluded by their licenses. No small anime-specific
depth model was found.

## 7. Captioning, tagging, and transcription

### Vision-language models

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| Gemma 4 26B A4B QAT (current default) | 2026-04 | 25.2B total, 3.8B active, GGUF 14.4 GB | Apache 2.0 | VLM endpoint | Yes | [HF](https://huggingface.co/google/gemma-4-26b-a4b-it), [QAT GGUF](https://huggingface.co/google/gemma-4-26B-A4B-it-qat-q4_0-gguf) |
| Gemma 4 31B | 2026-04 | 30.7B dense | Apache 2.0 | VLM endpoint | Moderate | [HF](https://huggingface.co/google/gemma-4-31b-it) |
| Gemma 4 E2B, E4B, 12B | 2026-04 | 2.3B and 4.5B effective, 12B | Apache 2.0 | VLM endpoint, not downloaded locally | Yes | [HF](https://huggingface.co/google/gemma-4-26b-a4b-it) |
| Qwen3.6-35B-A3B | 2026-04 | 35B total, 3B active | Apache 2.0 | VLM endpoint | Yes | [HF](https://huggingface.co/Qwen/Qwen3.6-35B-A3B) |
| Qwen3.8-27B | 2026-08 | 27B dense | Apache 2.0 | VLM endpoint | Moderate | [HF](https://huggingface.co/Qwen/Qwen3.8-27B) |
| Qwen3.5-9B (also 0.8B, 2B, 4B) | 2026-02 to 03 | 9B | Apache 2.0 | VLM endpoint, not downloaded locally | Yes | [HF](https://huggingface.co/Qwen/Qwen3.5-9B) |
| Qwen3-VL-8B | 2025 | About 9B | Apache 2.0 | VLM endpoint, present locally | Yes, superseded | [HF](https://huggingface.co/Qwen/Qwen3-VL-8B-Instruct), [arXiv 2511.21631](https://arxiv.org/abs/2511.21631) |
| Muse Glimmer 30B | 2026-08 | 29.6B dense | Apache 2.0 | VLM endpoint, present locally | Moderate | [HF](https://huggingface.co/meta-models/Muse-Glimmer-30B) |
| JoyCaption Beta One | Unverified | 8B, SigLIP 2 with Llama 3.1 | Unverified, Llama 3.1 terms likely | GGUF through LM Studio | Yes | [HF](https://huggingface.co/fancyfeast/llama-joycaption-beta-one-hf-llava) |
| Nemotron 3 Nano 4B | 2026-03-16 | 3.97B | NVIDIA Nemotron Open Model License | Text only | Not usable for images | [HF](https://huggingface.co/nvidia/NVIDIA-Nemotron-3-Nano-4B-BF16) |
| LFM2-24B-A2B | 2025-11 | 24B total, 2.3B active | LFM Open License v1.0 | Text only | Not usable for images | [HF](https://huggingface.co/LiquidAI/LFM2-24B-A2B) |

### Dedicated OCR vision-language models

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| OvisOCR2 | 2026-07-15 | 0.8B, Qwen3.5-0.8B based, GGUF available | Apache 2.0 | VLM endpoint | Yes | [HF](https://huggingface.co/ATH-MaaS/OvisOCR2) |
| PaddleOCR-VL-1.6 | 2026-05-28 | 0.9B | Apache 2.0 | VLM endpoint | Yes | [HF](https://huggingface.co/PaddlePaddle/PaddleOCR-VL-1.6), [arXiv 2606.03264](https://arxiv.org/abs/2606.03264) |
| TeleOCR | 2026-08-17 | 1.2B, Chinese and English only | Apache 2.0 | VLM endpoint | Yes | [HF](https://huggingface.co/StarDoc-AI/TeleOCR) |
| GLM-OCR | 2026-03-11 | 0.9B | MIT | vLLM, SGLang, Ollama; LM Studio unverified | Yes | [HF](https://huggingface.co/zai-org/GLM-OCR) |
| DeepSeek-OCR-2 | 2026-01-28 | 3B | Apache 2.0 | VLM runtimes | Yes | [HF](https://huggingface.co/deepseek-ai/DeepSeek-OCR-2) |
| dots.ocr | 2025-07-30 | About 3B | MIT | VLM runtimes | Yes, superseded | [HF](https://huggingface.co/rednote-hilab/dots.ocr) |

### Anime taggers

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| WD v3 taggers (roadmap pick) | 2024 | Up to about 0.3B | Apache 2.0 | ONNX | Yes, superseded | [PixAI comparison](https://huggingface.co/pixai-labs/pixai-tagger-v0.9) |
| Redstonexs danbooru-tagger-v1 | 2026-08-25 | EVA02-L, 24k tags, ONNX 660 MB | Apache 2.0 | ONNX | Yes | [HF](https://huggingface.co/Redstonexs/danbooru-tagger-v1) |
| PixAI tagger v0.9 | 2025-04 | About 1.27 GB | Apache 2.0 | ONNX from DeepGHS | Yes | [HF](https://huggingface.co/pixai-labs/pixai-tagger-v0.9) |
| WD EVA02 Tagger 2026 Canary | 2026-05 | 0.3B, 16,473 tags | Apache 2.0 | Safetensors through timm, no ONNX | Watch | [HF](https://huggingface.co/ashen-sensored/wd-eva02-tagger-2026-canary) |
| Camie tagger v2 | Unverified | 143M, 70,527 tags | GPL-3.0 | ONNX | Excluded for a non-copyleft tool | [HF](https://huggingface.co/Camais03/camie-tagger-v2) |

### Choice among the local LM Studio models

LM Studio's own model listing on port 8000 was read during the research. It classifies Gemma 4
26B A4B, Gemma 4 31B, Qwen3.6-35B-A3B, Qwen3.8-27B, Qwen3-VL-8B, and Muse Glimmer 30B as vision
models, and Nemotron 3 Nano 4B and LFM2-24B-A2B as text-only models. At that moment only Gemma 4
26B A4B QAT was in the loaded state, and the others were downloaded.

| Subtask | Best local choice | Reason |
| --- | --- | --- |
| Dataset captions | Gemma 4 26B A4B QAT, with Qwen3.6-35B-A3B as the alternative | Only 3.8B and 3B active parameters. Qwen3.6 reports the higher MMMU score |
| Text transcription and comic OCR | Qwen3.8-27B | Highest OmniDocBench 1.5 score of the local models at 91.1, against 89.9 for Qwen3.6 |
| Best Gemma for OCR | Gemma 4 31B | OmniDocBench 1.5 edit distance 0.131, against 0.149 for the 26B A4B model, lower is better |
| Object boxes for `split_objects` | Qwen3.6-35B-A3B, or Gemma 4 with its y-first box order | Qwen3.6 reports RefCOCO 92.0, Gemma 4 emits `box_2d` natively |
| Translation of a transcription | Any of them, including Nemotron 3 Nano 4B or LFM2-24B-A2B | Text-only work, where the small text models are fastest |

Qwen3.6 and Qwen3.8 think by default, so the pipeline's `reasoning_effort: none` default matters
for them as it does for Gemma 4. The Gemma 4 card lists visual token budgets from 70 to 1120 and
recommends the high budgets for OCR. A local test request with an image used only 141 prompt
tokens in total, which suggests a low budget for dense text, but that inference is unverified.

### Structured output

LM Studio documents `response_format` with `type: json_schema` on its OpenAI compatible endpoint.
It is enforced through grammar-constrained sampling for GGUF models and through Outlines for MLX
models, and the documentation warns that models below 7B parameters may be unreliable
([LM Studio docs](https://lmstudio.ai/docs/developer/openai-compat/structured-output)). A strict
schema request against the loaded Gemma 4 26B A4B model returned valid, schema-conforming JSON both
with and without an image, with `reasoning_effort: none`. The roadmap's structured `transcribe`
entry can therefore be built on the existing client without a new model.

### Recommendation

The VLM route is the right one for captions and transcription, as the user expects. Keep Gemma 4
26B A4B QAT as the caption default and use Qwen3.8-27B for text transcription. For bulk
document-style OCR, the 0.8B to 0.9B dedicated OCR models (OvisOCR2 and PaddleOCR-VL-1.6, both
Apache 2.0 with GGUF builds) score about 96 on OmniDocBench against 89 to 91 for the local
generalists, and they drop in by changing the `model` field. They are tuned for document pages,
so their comic performance is unverified.

Anime tagging is the one area where the evidence does not support replacing a tagger with a VLM.
No benchmark was found in either direction, and dedicated Danbooru taggers are still actively
developed in 2026. The WD v3 models that the roadmap names are superseded, but by newer taggers
rather than by VLMs. PixAI v0.9 reports a character F1 of 0.865 against about 0.608 for WD v3, and
Redstonexs danbooru-tagger-v1 reports a macro F1 of 0.489 against 0.473 for WD EVA02 Large v3. The
recommendation is to produce natural-language captions and free-form tags through the VLM, and to
add the roadmap's `tag` task with Redstonexs danbooru-tagger-v1 or PixAI v0.9 only when exact
booru vocabulary or character names matter. Camie v2 is GPL-3.0.

## 8. Comic OCR, text detection, and text removal

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| comic-text-and-bubble-detector | Unverified | 42.9M, RT-DETR-v2, no NMS | Apache 2.0 | ONNX | Yes | [HF](https://huggingface.co/ogkalu/comic-text-and-bubble-detector) |
| Manga-Bubble-YOLO | 2026 (YOLO26 architecture) | 2.4M and 9.5M, manga only | Apache 2.0 per card, Ultralytics AGPL inheritance unverified | ONNX, NMS-free | Yes | [HF](https://huggingface.co/Kiuyha/Manga-Bubble-YOLO) |
| comic-text-detector | Unverified | Unverified | GPL-3.0 | PyTorch, ONNX unverified | Excluded for a non-copyleft tool | [GitHub](https://github.com/dmMaze/comic-text-detector) |
| Baberu-OCR | Unverified | 115M, ONNX 242 MB and 121 MB | Apache 2.0 | ONNX | Yes | [HF](https://huggingface.co/genshiai-daichi/baberu-ocr) |
| manga-ocr | 2022 | About 400 MB, Japanese only | Apache 2.0 | ONNX export | Yes | [GitHub](https://github.com/kha-white/manga-ocr), [ONNX](https://huggingface.co/mayocream/manga-ocr-onnx) |
| PP-OCRv6 | 2026-06 | 1.5M, 7.7M, 34.5M | Apache 2.0 | ONNX | Yes | [HF blog](https://huggingface.co/blog/PaddlePaddle/pp-ocrv6), [GitHub](https://github.com/PaddlePaddle/PaddleOCR) |
| PP-OCRv5 | Unverified | Unverified | Apache 2.0 | ONNX through RapidOCR | Yes, needed for Korean | [RapidOCR models](https://rapidai.github.io/RapidOCRDocs/main/model_list/) |
| Magiv3 | 2025-03-30 | 0.8B, Florence-2 based | Non-commercial | PyTorch | Excluded | [HF](https://huggingface.co/ragavsachdeva/magiv3) |
| lama-manga-onnx-dynamic (AnimeMangaInpainting) | Unverified | big-lama fine-tuned on 300k manga and anime images | MIT base, Apache 2.0 export | ONNX, dynamic shape | Moderate | [Base](https://huggingface.co/dreMaz/AnimeMangaInpainting), [ONNX](https://huggingface.co/ogkalu/lama-manga-onnx-dynamic) |
| LaMa ONNX | 2021 | Fixed 512 x 512 | Apache 2.0 | ONNX | Moderate | [HF](https://huggingface.co/Carve/LaMa-ONNX) |
| MI-GAN | 2023-10 | ONNX at 256 and 512 | MIT code, weights distilled from an NVIDIA non-commercial model | ONNX | Excluded pending license review | [GitHub](https://github.com/Picsart-AI-Research/MI-GAN) |
| Moebius | 2026-06-17 | 0.22B latent diffusion | Apache 2.0 | PyTorch | GPU only, watch | [arXiv 2606.19195](https://arxiv.org/abs/2606.19195), [GitHub](https://github.com/hustvl/Moebius) |

For `detect_bubbles`, the RT-DETR based comic-text-and-bubble-detector is the recommended model. It
is Apache 2.0, ships ONNX, needs no non-maximum suppression, separates bubbles, text in bubbles,
and free text, and was trained on manga, webtoons, manhua, and western comics. For reading the
detected text, the VLM with a JSON schema is the general route, because it handles reading order
and many languages in one request. The MangaOCR benchmark paper reports near-zero scores for
general multimodal models before fine-tuning, though, so comic OCR through the VLM must be
validated ([arXiv 2505.20298](https://arxiv.org/abs/2505.20298)). For Japanese, Baberu-OCR on the
detected crops is a small ONNX alternative that reports a lower character error rate than
manga-ocr on Manga109 (0.0345 against 0.0422). For `remove_text`, lama-manga-onnx-dynamic replaces
the roadmap's plain big-lama, because it is fine-tuned on manga and anime and accepts dynamic
shapes. Moebius is the most promising lightweight 2026 successor under Apache 2.0, but it has no
ONNX export. Magiv3 and MI-GAN are excluded by their licenses.

## 9. Pose, line art, and edges

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| DWPose (roadmap pick) | 2023 | ONNX 134 MB pose, 217 MB YOLOX-L detector | Apache 2.0 | ONNX | Yes, superseded | [GitHub](https://github.com/IDEA-Research/DWPose), [HF](https://huggingface.co/yzd-v/DWPose/tree/main) |
| RTMW-l and RTMW-x | 2024-07 | 4.3 to 29.3 GFLOPs, params unpublished | Apache 2.0 | ONNX through OpenMMLab SDK files and rtmlib | Yes | [arXiv 2407.08634](https://arxiv.org/html/2407.08634), [mmpose](https://github.com/open-mmlab/mmpose/tree/main/projects/rtmpose), [rtmlib](https://github.com/Tau-J/rtmlib) |
| RTMO-s, m, l | 2023 | Body only, 17 keypoints | Apache 2.0 | ONNX through rtmlib | Yes | [rtmlib](https://github.com/Tau-J/rtmlib) |
| ViTPose++ base | 2022 | 0.1B | Apache 2.0 | Transformers | Yes, dated | [HF](https://huggingface.co/usyd-community/vitpose-plus-base) |
| SDPose | 2025-09 (arXiv) | Stable Diffusion U-Net based | Weights unverified | PyTorch | GPU only | [arXiv 2509.24980](https://arxiv.org/abs/2509.24980) |
| Canny | Not applicable | No model | Not applicable | Pure Rust | Yes | [Roadmap](roadmap.md) |
| TEED | 2023 | 58K params | MIT | PyTorch, ONNX export unverified | Yes | [GitHub](https://github.com/xavysp/TEED) |
| MangaLineExtraction | 2017 | 43.1M | MIT | PyTorch, needs export | Yes after export | [GitHub](https://github.com/ljsabc/MangaLineExtraction_PyTorch), [HF](https://huggingface.co/p1atdev/MangaLineExtraction-hf) |
| AniLines | 2025-02 | Unverified | MIT | PyTorch, needs export | Yes after export | [GitHub](https://github.com/zhenglinpan/AniLines-Anime-Lineart-Extractor) |
| controlnet_aux lineart_anime | 2023 | 218 MB `netG.pth` | Weights tagged "Other" | PyTorch | Unclear license | [HF](https://huggingface.co/lllyasviel/Annotators/tree/main) |
| Anime2Sketch | 2021 | Unverified | MIT | PyTorch | Yes after export | [GitHub](https://github.com/Mukosame/Anime2Sketch) |
| Sapiens and Sapiens2 pose | 2024 and 2026 | 0.1B and up, humans only | CC BY-NC 4.0 and custom restricted | PyTorch | Excluded | [Sapiens2](https://github.com/facebookresearch/sapiens2) |

RTMW should replace DWPose in the roadmap's `pose` entry. It is the official successor from the
same group, keeps the 133 keypoint whole-body layout, improves COCO-WholeBody AP from 66.5 to 70.1
for the large model, and was trained with Human-Art, which covers drawn and stylized people. Its
ONNX files run with ONNX Runtime alone, as rtmlib shows, and it still needs a person detector.
For edges, Canny in Rust is the zero-cost option, and TEED is a 58K parameter MIT model for soft
learned edges. For anime and manga line art, MangaLineExtraction and AniLines are the cleanly
licensed candidates, and AniLines is the newest. Both need an ONNX export and validation, and they
are preferable to `lineart_anime`, whose weight license is unclear. No 2025 or 2026 line art model
with a ready ONNX file was found.

## 10. Aesthetic scoring and near-duplicate detection

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| CLIP ViT-L/14 with the LAION predictor (roadmap pick) | 2022 | ViT-L plus a small MLP | Apache 2.0 | ONNX feasible | Yes, obsolete and photo biased | [GitHub](https://github.com/christophschuhmann/improved-aesthetic-predictor) |
| SigLIP 2 base vision tower | 2025-02-20 | 86M, ONNX 186 MB fp16, 94.6 MB int8 | Apache 2.0 | ONNX | Yes | [arXiv 2502.14786](https://arxiv.org/abs/2502.14786), [ONNX](https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/tree/main/onnx) |
| SigLIP 2 So400m vision tower | 2025-02-20 | About 400M, ONNX 857 MB fp16, 434 MB int8 | Apache 2.0 | ONNX | Moderate | [ONNX](https://huggingface.co/onnx-community/siglip2-so400m-patch14-384-ONNX/tree/main/onnx) |
| DINOv3 ViT-S/16 | 2025-08-13 | 21.6M, ONNX 86.3 MB, 21.8 MB quantized | DINOv3 License, attribution and use restrictions | ONNX | Yes | [HF](https://huggingface.co/facebook/dinov3-vits16-pretrain-lvd1689m), [License](https://ai.meta.com/resources/models-and-libraries/dinov3-license/), [ONNX](https://huggingface.co/onnx-community/dinov3-vits16-pretrain-lvd1689m-ONNX/tree/main/onnx) |
| PE-Core B16 | 2025-04-17 | 0.09B vision | Apache 2.0 | PyTorch, no ONNX | Yes after export | [HF](https://huggingface.co/facebook/PE-Core-B16-224) |
| TIPSv2 B14 | 2026-04 | 86M vision | Apache 2.0 | PyTorch and JAX | No advantage over SigLIP 2 | [HF](https://huggingface.co/google/tipsv2-b14) |
| MobileCLIP2 | 2025-08 | 11.4M image encoder for S0 | Apple AMLR, non-commercial | PyTorch | Excluded | [License](https://huggingface.co/apple/MobileCLIP2-B/blob/main/LICENSE) |
| jina-clip-v2 | 2024-12-11 | 304M image encoder | CC BY-NC 4.0 | ONNX | Excluded | [HF](https://huggingface.co/jinaai/jina-clip-v2) |
| AestheticSigLIP | 2026 | About 430M, 1.72 GB checkpoint | Apache 2.0 | PyTorch, needs export | Moderate | [HF](https://huggingface.co/somepago/AestheticSigLIP) |
| Aesthetic Predictor V2.5 | 2024-05 to 12 | SigLIP 1 So400m plus a small MLP | AGPL-3.0 | Head is easy to export, backbone ONNX not found | Excluded for a non-copyleft tool | [GitHub](https://github.com/discus0434/aesthetic-predictor-v2-5) |
| deepghs anime_aesthetic | About 2023 | 37.2M to 65.9M, ONNX 418 MB | OpenRAIL | ONNX | Yes, weak accuracy | [HF](https://huggingface.co/deepghs/anime_aesthetic) |
| VisualQuality-R1-7B | 2025-05-20 | About 8B | MIT | VLM runtimes, GGUF unverified | GPU only, technical quality rather than aesthetics | [HF](https://huggingface.co/TianheWu/VisualQuality-R1-7B) |
| ArtiMuse | 2025-09 | 8B, InternVL3 based | Apache 2.0 per card | Transformers | GPU only | [HF](https://huggingface.co/Thunderbolt215215/ArtiMuse) |
| deepghs CCIP | 2023-11 | ONNX | OpenRAIL | ONNX | Yes, same-character matching only | [HF](https://huggingface.co/deepghs/ccip_onnx) |
| image_hasher crate 3.1.1 | 2026-02-21 | No model | MIT or Apache 2.0 | Pure Rust | Yes | [crates.io](https://crates.io/api/v1/crates/image_hasher) |

The roadmap's CLIP with LAION predictor plan is outdated, and no permissive, anime-tuned,
ONNX-ready aesthetic scorer from 2025 or 2026 exists. The newest scorers are either 7B to 8B
multimodal models or small heads trained on labels produced by large VLMs, as AestheticSigLIP was.
That supports the VLM route. `score` should ask the loaded model for a rubric-based score from 1 to
10 through a JSON schema, which reuses the `transcribe` client. For `dedupe`, a two-stage design is
recommended. A perceptual hash from `image_hasher` catches exact and re-encoded copies at no model
cost, and cosine similarity between SigLIP 2 base embeddings catches crops, recolors, and
near-identical panels. The same 95 MB int8 SigLIP 2 model could later carry a small linear
aesthetic head trained on VLM scores of CropDeck's own crops, as a fast pre-filter. DINOv3 ViT-S is
a stronger purely visual embedding, but its license requires "Built with DINOv3" attribution and
adds use restrictions.

## 11. JPEG artifact removal and restoration

| Model | Released | Params and size | License | Runtime path | Low-resource verdict | Source |
| --- | --- | --- | --- | --- | --- | --- |
| FBCNN (roadmap pick) | 2021 | ONNX about 288 MB | Apache 2.0 | Third party ONNX with dynamic sizes | Moderate | [GitHub](https://github.com/jiaxi-jiang/FBCNN), [ONNX](https://huggingface.co/Hawkynt/photomanager-models) |
| SCUNet PSNR and GAN (roadmap pick) | 2022 | ONNX 91.3 MB each | Apache 2.0 code, MIT on the export | ONNX | Moderate, a denoiser rather than a deblocker | [GitHub](https://github.com/cszn/SCUNet), [ONNX](https://huggingface.co/deepghs/image_restoration/tree/main) |
| 1xDeJPG_realplksr_otf | 2024-07-09 | ONNX 28.2 MB | CC BY 4.0 | ONNX | Yes | [OpenModelDB](https://openmodeldb.info/models/1x-DeJPG-realplksr-otf) |
| 1x DeJPG OmniSR | 2023-08-02 | 6.2 MB `.pth` | CC BY 4.0 | PyTorch, needs export | Yes after export | [OpenModelDB](https://openmodeldb.info/models/1x-DeJPG-OmniSR) |
| 1xgaterv3_r_restore | 2024-10-14 | Unverified | CC BY 4.0 | ONNX | Yes, general restoration | [Release](https://github.com/Phhofm/models/releases/tag/1xgaterv3_r_restore) |
| OpenComic AI artifact removal | 2026 | Compact, lite, and full tiers, sizes unverified | CC BY 4.0 weights, MIT code | Format unverified | Watch | [Training](https://github.com/ollm/opencomic-ai-training), [Models](https://github.com/ollm/opencomic-ai-models) |
| 1x MangaJPEGHQ and LQ | 2021-06-17 | 19.2 MB, grayscale manga | CC BY-NC-SA 4.0 | PyTorch | Excluded | [OpenModelDB](https://openmodeldb.info/models/1x-MangaJPEGHQ) |
| 1x StarSample V2.0 NS | 2026-02-12 | ONNX 31.9 MB or 63.6 MB, cartoons only | CC BY-NC-SA 4.0 | ONNX | Excluded | [OpenModelDB](https://openmodeldb.info/models/1x-StarSample-V2-NS) |
| DRUNet (DPIR) | 2021 | Unverified | MIT | PyTorch, plug-and-play loop | Not single pass | [GitHub](https://github.com/cszn/DPIR) |
| CODiff and SODiff | 2025 | One-step diffusion | Unverified | PyTorch | GPU only | [arXiv 2502.09873](https://arxiv.org/abs/2502.09873), [arXiv 2508.07346](https://arxiv.org/pdf/2508.07346) |

`1xDeJPG_realplksr_otf` is the best verified candidate for `dejpeg`. It has an official 28 MB ONNX
file, a commercial-friendly CC BY 4.0 license, and a same-size image-to-image contract, so it can
reuse the tiled `upscale` code with a scale of one. It was trained on photographs down to JPEG
quality 40, so it must be checked on illustration JPEGs before adoption. FBCNN remains the
principled alternative with blind quality estimation, but its only ONNX file is a 288 MB third
party export. No permissively licensed dejpeg model for anime or illustrations that ships ONNX was
found. The OpenModelDB anime and manga models are CC BY-NC-SA, and the newest academic work is
diffusion based. OpenComic AI, trained on generated comic art under CC BY 4.0, is the one to watch.

## Prioritized recommendations

| Priority | Task | Recommendation | Change from the roadmap or registry |
| --- | --- | --- | --- |
| 1 | Structured `transcribe` | `response_format` with a JSON schema on the existing client, confirmed working on the loaded Gemma 4 | None, and it unlocks `split_objects`, `score`, and comic OCR |
| 2 | `split_objects` | Connected components first, then VLM boxes through a JSON schema prompting SAM 2.1 Tiny ONNX for touching objects | Adds VLM grounding, and SAM 2.1 Tiny replaces MobileSAM |
| 3 | `resize` | Lanczos3 in linear light through `create_srgb_mapper`, with Mitchell as an option | New, and needs no new dependency |
| 4 | `refine_matte` and `remove_background` | ViTMatte small with a trimap, and BEN2 Base as a second general model | Adds BEN2, keeps ViTMatte |
| 5 | `estimate_depth` and `normal_map` | Depth Anything 3 Small ONNX, and MoGe-2 ViT-S normal ONNX for normals | Replaces DA2 Small after validation, and replaces Sobel normals, keeping them as the fallback |
| 6 | `score` and `dedupe` | VLM rubric score through a JSON schema, `image_hasher` plus SigLIP 2 base embeddings for duplicates | Replaces CLIP with the LAION predictor |
| 7 | `dejpeg` | `1xDeJPG_realplksr_otf` ONNX through the tiled path at scale one | Replaces FBCNN and SCUNet as the first candidate |
| 8 | `upscale` | Keep animevideov3, add `4xHFA2k_ludvae_realplksr_dysample` and `2x-Fallin-Soft` | Picks a permissive 2x model for the roadmap's 2x tier |
| 9 | Comics | comic-text-and-bubble-detector, VLM or Baberu-OCR for text, lama-manga-onnx-dynamic for removal | Replaces the YOLO bubble detector idea and plain big-lama |
| 10 | `tag` | VLM tags by default, Redstonexs danbooru-tagger-v1 or PixAI v0.9 when booru vocabulary matters | Replaces WD v3 |
| 11 | `pose` and `edge_map` | RTMW with a person detector, Canny, TEED, and MangaLineExtraction or AniLines after export | Replaces DWPose and lineart_anime |
| 12 | Text-prompted masks | SAM 3 on GPU deployments now, EfficientSAM3 once ONNX files and a clear license exist | New, watch item |

## Validation before adoption

Every new model must pass the same reference check as the current registry: an ONNX output that
matches the PyTorch reference on a published input, followed by a visual comparison on the images
in `.test-asset`. Beyond that, the following points need checking first.

| Item | What to check |
| --- | --- |
| Depth Anything 3 Small ONNX | Output names and meaning, agreement with PyTorch, the real parameter count, and whether it beats DA2 Small on illustrations. The export keeps its weights in a separate 105 MB `model.onnx_data` file next to a 0.6 MB graph, so the asset registry and `fetch` must download and verify both files |
| MoGe-2 ONNX | License tag of the ONNX repositories, which show none, and a correct reimplementation of focal and shift recovery |
| BEN2 Base and ViTMatte small | Edge quality against BiRefNet_lite on the props and weapons sheets, and trimap width scaling |
| VLM grounding | Coordinate order per model family, whether Qwen3.6 and Qwen3.8 keep Qwen3-VL's box format, and box accuracy on dense sheets |
| LM Studio image budget | How many visual tokens LM Studio sends for Gemma 4 and whether the budget can be raised for OCR |
| Comic OCR through a VLM | Accuracy and reading order on real comic pages, given the near-zero scores that general models showed on the MangaOCR benchmark |
| Dedicated OCR VLMs | Whether OvisOCR2 and PaddleOCR-VL-1.6 load in LM Studio and handle comics as well as documents |
| Super-resolution candidates | Every quality claim is the author's own, so compare against animevideov3 on CropDeck crops at equal compute |
| Dejpeg candidate | Behavior on illustration JPEGs, since the model was trained on photographs |
| Licenses | Whether Ultralytics-trained bubble detectors inherit AGPL-3.0, the weight license of EfficientSAM3, the DINOv3 and SAM terms, the LFM Open License terms, and JoyCaption's license |

### Unverified claims

The following points could not be confirmed from a fetched page and are recorded as open.

- The release dates of RMBG-2.0, withoutBG, ViTMatte small's ONNX export, Camie v2, Baberu-OCR, the ogkalu detectors, the lama-manga export, and
  JoyCaption Beta One.
- Whether any ONNX export exists for BiRefNet_dynamic, BiRefNet_lite-2K, ToonOut, FeyNoBg, ZIM,
  EfficientTAM, EfficientSAM3, SPANV2, ESC, TEED, AniLines, or Real-CUGAN.
- The parameter counts of EfficientSAM, EdgeTAM, EfficientTAM, RTMW, FBCNN, SCUNet, the community
  super-resolution models, where only file sizes were verified, and the true count of DA3 Small.
- The license of Grounding DINO Tiny, the per-file license of the `lllyasviel/Annotators` weights,
  the SDPose weights, and OV-DEIM.
- The LLMDet Tiny LVIS score, which is 44.7 on GitHub and 50.7 on the model card.
- Whether the Metric3D ONNX export includes the normal head.
- Whether any VLM beats dedicated Danbooru taggers on tag F1, since no benchmark was found in
  either direction.
- Any head-to-head comparison showing that a newer compact 4x anime model beats
  realesr-animevideov3.
- Whether linear-light downscaling visibly thins dark line art compared with sRGB downscaling.
