# Pipeline Roadmap

This document collects candidate tasks for later pipeline versions. None of them is implemented.
Each entry names the model or algorithm that would back it, why it fits CropDeck's sources, which
are concept sheets, illustrations, comics, and webtoons, and what it would cost to add. Models are
only candidates until they pass the same reference validation as the current registry.

## Recommended order

| Priority | Task | Why first |
| --- | --- | --- |
| 1 | `split_objects` | Turns one concept sheet into one cutout per prop, which is the most common manual step today |
| 2 | `tag` | Local, fast dataset tags for anime material without an LLM round trip |
| 3 | `refine_matte` | Fixes hair, smoke, and glow edges that salient object models cut hard |
| 4 | `metadata` | Makes every output traceable and matches the JSON manifest item in the CropDeck roadmap |
| 5 | `pad` | Completes `resize` for training buckets that must not crop |

## Segmentation and matting

| Task | Backing | Value | Cost |
| --- | --- | --- | --- |
| `split_objects` | Connected components of the existing segmentation mask, each trimmed and written as `<stem>_<index>.png`, with a minimum area to drop specks | The test sheets hold 4 to 12 separate props each, and point prompts isolate only one per run | Needs one step to produce several outputs. The runner would treat the remaining steps as a sub-pipeline per object, so it is an engine change as well as a task |
| `refine_matte` | ViTMatte small (`vitmatte-small-composition-1k.onnx`, 114 MB, in the rembg release) with a trimap built by eroding and dilating the current alpha | Soft alpha for hair, fur, smoke, magic glows, and semi-transparent glass, which appear in the props and weapons sheets | One more model family. The trimap width must scale with image size |
| `segment_prompt` | MobileSAM encoder (`mobile_sam.encoder.onnx`, 28 MB) with the SAM ViT-B decoder, point and box prompts | Separates touching or overlapping objects, where connected components fail | Two sessions and prompt coordinate transforms. The encoder output can be cached per image for several prompts |
| `defringe` | Closed form foreground color estimation on the alpha band, without a model | Removes the dark or colored rim that remains when a cutout from a dark sheet is placed on a light background | Small and pure Rust |

## Restoration

| Task | Backing | Value | Cost |
| --- | --- | --- | --- |
| `dejpeg` | FBCNN or SCUNet ONNX exports | CropDeck exports and web sourced sheets are often JPEG. Removing block artifacts before `upscale` stops the upscaler from sharpening them | Tiled like `upscale`, so the tiling code can be shared |
| `upscale` 2x models | `RealESRGAN_x2plus` or a 2x SPAN export | Halves compute when the target tier is only 2x the crop | Registry entries and scale aware defaults, since the tiling already derives the scale |
| `restore_faces` | GFPGAN v1.4 | Portrait crops from low resolution sources | Face detection, alignment, and paste back. CodeFormer is excluded because its license forbids commercial use |

## Conditioning maps for image generation

| Task | Backing | Value | Cost |
| --- | --- | --- | --- |
| `normal_map` | Sobel gradients of the existing depth output, without a model | Normal maps for relighting and ControlNet from the same run that produced depth | Small. It reuses the depth plane before quantization |
| `edge_map` | Canny in pure Rust, or an anime line art extractor from `controlnet_aux` exported to ONNX | Line art and edge conditioning, which suits cel shaded anime crops | Canny is small, the line art model is one more single plane model |
| `pose` | DWPose or RTMPose ONNX | Skeletons for character crops and ControlNet pose conditioning | Detector plus keypoint model and a renderer for the skeleton image |

## Dataset tooling

| Task | Backing | Value | Cost |
| --- | --- | --- | --- |
| `tag` | WD14 tagger v3 (SmilingWolf `wd-eva02-large-tagger-v3` or the smaller `wd-convnext-tagger-v3`) with its tag CSV | Booru style tags written as `<stem>.txt` or merged into the caption, in well under a second per image | One classification model and a threshold per tag category |
| `score` | CLIP ViT-L/14 image embedding with the LAION aesthetic predictor head | Filters weak crops out of a dataset automatically | Needs conditional execution, such as skipping the remaining steps below a threshold |
| `metadata` | JSON sidecar with the source path, crop, every step with its settings, model names and checksums, and output paths | Reproducible datasets and provenance for every generated file | Small. The runner already knows every value |
| `pad` | Canvas extension to an exact size or aspect ratio with transparent or solid fill | Training buckets that must keep the whole subject, which `fill` would crop | Small |
| `dedupe` | Perceptual hash (dHash or pHash) sidecar, with an optional skip when a hash was already seen in the output directory | Keeps repeated panels and near duplicates out of datasets | Needs state shared across jobs of one invocation |
| Structured `transcribe` | `response_format` with a JSON schema in the OpenAI compatible request | Machine readable output, such as speech bubble text with reading order for comics, instead of free text | Small request change plus a schema field and JSON output |

## Comics and webtoons

| Task | Backing | Value | Cost |
| --- | --- | --- | --- |
| `detect_bubbles` | A YOLO style speech bubble detector exported to ONNX | Masks and boxes for text regions, as input for OCR, translation, or cleaning | Detector post processing with non-maximum suppression |
| `remove_text` | LaMa inpainting (`big-lama` ONNX) over the bubble mask | Clean art for datasets and redrawing | Large model and a mask dilation policy |
| `translate` | The existing chat client with a translation prompt over the structured transcription | Localized reading copies next to the originals | Small once structured transcription exists |

## Engine features these tasks need

| Feature | Needed by |
| --- | --- |
| Fan-out, where one step yields several images that each continue through the remaining steps | `split_objects`, `detect_bubbles` |
| Conditional steps, such as stopping a job when a score is below a threshold | `score`, `dedupe` |
| State shared across the jobs of one invocation | `dedupe` |
| GPU execution providers behind cargo features, CUDA on x86_64 Linux and DirectML on Windows | Every model task, especially BiRefNet and larger upscalers |
| fp16 model variants selected per execution provider | GPU runs, where they halve memory |
