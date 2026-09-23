# Pipeline Architecture

## Purpose and boundary

CropDeck stays a lightweight native application without neural runtimes. `cropdeck-pipeline` is
the bundled external pipeline program. It lives in the `pipeline` workspace member, links
ONNX Runtime and an HTTP client, and never becomes a dependency of the `cropdeck` binary.

CropDeck uses protocol 1 through four commands:

```shell
cropdeck-pipeline describe
cropdeck-pipeline validate --pipeline -
cropdeck-pipeline run --pipeline - --output <file> --on-exists increment <export>
cropdeck-pipeline fetch --pipeline -
```

`-` reads the pipeline document from standard input. Arguments are separate values, so no shell
interpolation is involved. `describe` reports the versioned task catalog used by CropDeck's step
editor, and `validate` checks the document without opening models or images. `run` and `fetch`
write JSON event lines to standard output and human-readable logs to standard error. Exit code 0
means success, 1 means a job failed, and 2 means invalid arguments or a document. The input export
is never modified, so pipeline failures cannot invalidate a crop receipt.

## Components

| Module | Responsibility |
| --- | --- |
| `spec` | Deserializes and validates the versioned pipeline document into typed steps |
| `catalog` | Describes the tasks, their editable fields, and templates from bundled examples |
| `runner` | Executes steps in order, owns the working image, and assigns collision free output paths |
| `tasks::background` | Segmentation model profiles, mask prediction, point selection |
| `tasks::upscale` | Super-resolution model registry and tiled inference |
| `tasks::resize` | Fit, fill, and stretch resampling |
| `tasks::depth` | Depth model registry, patch aligned input sizing, 16-bit quantization |
| `tasks::transcribe` | Builds vision chat requests from the working image, with an optional JSON schema for structured replies |
| `inference` | Tensor type, NCHW packing, the `InferenceSession` and `ModelProvider` traits, and the cached ONNX Runtime provider |
| `llm` | OpenAI compatible chat completion types and the `ChatClient` trait with its HTTP implementation |
| `assets` | Registry of model files with download URLs, sizes, and SHA-256 checksums |
| `fetch` | Streaming, checksum verified model downloads |
| `imaging` | Loading, saving, alpha handling, trimming, color bleed, and SIMD resampling |
| `mask` | Mask activation, connected component selection, alpha combination |
| `tiling` | Tile grid with overlap |

## Execution flow

```mermaid
flowchart LR
    Spec["pipeline.json"] --> Runner
    Input["export image"] --> Runner
    Runner -->|"image steps"| Working["working RGBA image"]
    Working --> Runner
    Runner -->|"estimate_depth"| Depth["stem_depth.png"]
    Runner -->|"transcribe"| Text["stem.txt or stem.json"]
    Runner -->|"save"| Snapshot["stem_suffix.png"]
    Runner -->|"end of steps"| Final["output image"]
    Runner --> Events["JSON events on stdout"]
```

The runner holds a single working image. Image steps (`crop`, `remove_background`, `trim`,
`upscale`, `resize`) consume it and return a new one. Analysis steps (`estimate_depth`,
`transcribe`) and `save` read it and write side outputs without changing it. Because every step
reads the same working image, the order in the pipeline document is the order of effect. For
example, a `transcribe` step before `upscale` captions the original crop, while one after
`remove_background` captions the cutout.

Before a job starts, the runner plans its final and side outputs. The default `fail` policy
rejects any existing path; `increment` finds one free stem for all outputs, and `overwrite` is
available only when explicitly requested. Every output is written to a temporary file in its
destination directory and then published atomically. CropDeck always uses `increment`, so
re-running a pipeline cannot silently replace an earlier result. Completed side outputs remain
when a later step fails, but an incomplete output is never exposed under its final name.

## Model sessions

`OnnxModelProvider` loads a model the first time a step needs it and keeps the session for the
rest of the process, so a batch of inputs pays the loading cost once and all upscale tiles share
one session. Tasks only see the `ModelProvider` and `InferenceSession` traits, which is what lets
the unit tests replace the models with deterministic fakes.

## Recommended ordering

1. Crop and remove the background before upscaling. Segmentation runs at a fixed model resolution
   anyway, and upscaling a trimmed cutout processes far fewer pixels.
2. Upscale before resizing to a target tier. The network reconstructs detail at 4x, and Lanczos
   downscaling to the tier keeps that sharpness without aliasing.
3. Run `estimate_depth` and `transcribe` after the final geometric step so that their outputs
   align with and describe the final image.

## Failure behavior

A failing step aborts its job with a typed error that names the cause, such as a missing model
file with a hint to run `fetch`, an unexpected tensor shape, a crop outside the image, a point
without foreground nearby, an HTTP status from the LLM server, or an empty completion. Outputs
written by earlier steps of that job remain on disk, while the final image is not written. Other inputs of the same invocation continue.
