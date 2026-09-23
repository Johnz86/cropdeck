# CropDeck Post-Processing Pipeline

`cropdeck-pipeline` is a standalone command line tool that post-processes images exported by
CropDeck. A pipeline is a JSON document that lists tasks in the order they run. Every task reads
the current working image, and image tasks replace it, while analysis tasks write side outputs
next to the final image. Tasks can appear in any order and more than once.

| Task | Effect | Output |
| --- | --- | --- |
| `crop` | Cuts a rectangle out of the working image | replaces the image |
| `remove_background` | Neural foreground segmentation, optionally keeping only the object under a point | replaces the image with an RGBA cutout |
| `trim` | Crops to the visible pixels with an optional margin | replaces the image |
| `upscale` | Tiled 4x neural super-resolution that preserves transparency | replaces the image |
| `resize` | High quality Lanczos downscaling in `fit`, `fill`, or `stretch` mode | replaces the image |
| `estimate_depth` | Monocular depth estimation | `<stem>_depth.png`, 16-bit grayscale |
| `transcribe` | Captioning or text transcription through an OpenAI compatible vision LLM, optionally as JSON constrained by a schema | `<stem>.txt`, or `<stem>.json` with a schema |
| `save` | Writes a snapshot of the working image | `<stem><suffix>.<ext>` |

The final working image is always written to the requested output path, which must end in
`.png`, `.jpg`, `.jpeg`, or `.webp`. PNG and WebP keep transparency, while JPEG outputs are
flattened onto white. Inputs are decoded by content rather than extension, EXIF orientation is
deliberately ignored so that crop and point coordinates match CropDeck's pixel space, and images
above 268 million pixels (1 GiB as RGBA) are rejected instead of exhausting memory.

## Quick start

```shell
cargo build --release -p cropdeck-pipeline
cd pipeline
../target/release/cropdeck-pipeline fetch
../target/release/cropdeck-pipeline run \
    --pipeline examples/isolate-and-upscale.json \
    --output out/prop.png \
    .test-asset/props.jpg
```

`fetch` downloads every registered model into `models/` and verifies its SHA-256 checksum. Add
`--pipeline <file>` to download only the models that pipeline needs. Models already present with
a matching checksum are skipped. The models directory defaults to `models` and can be changed with
`--models-dir` or the `CROPDECK_PIPELINE_MODELS` environment variable.

`run` accepts one input with `--output <file>` or several inputs with `--output-dir <dir>`, where
every output is named after its input stem with a `.png` extension. It refuses to overwrite an
existing final or side output by default. Use `--on-exists increment` to select the first free
stem, including when the requested output names the input, or `--on-exists overwrite` when
replacement is intentional, although even then a job never replaces an output that an earlier job
of the same invocation wrote. Every output is staged in its destination directory, published only
after the write finishes, and receives the permissions of a newly created file under the current
umask. Logs go to standard error;
standard output contains one JSON event per line. The process exits with code 1 when any input
fails, but it still processes the remaining inputs. Invalid arguments or documents exit with code
2.

```json
{"event":"job_started","input":"exports/page_004_001.png","steps":2}
{"event":"step_started","index":0,"task":"estimate_depth"}
{"event":"step_finished","index":0,"task":"estimate_depth","elapsed_ms":812}
{"event":"job_finished","input":"exports/page_004_001.png","outputs":["out/page_004_001_depth.png","out/page_004_001.png"],"elapsed_ms":5423}
```

`job_failed` includes an `error` message. `fetch` emits `download_started`,
`download_progress`, and `download_finished`. Unknown events and fields may be added without
changing protocol 1. Scripts that read the old report line can continue reading `outputs` from
`job_finished`.

## Program protocol

`describe` prints one JSON object with protocol version 1, the program identity, document
version, task descriptors, and templates. CropDeck uses the descriptors to render the Pipelines
editor, so new tasks need no CropDeck release. `validate --pipeline <file>` parses a document
without opening images or models; it writes an error object to standard output and exits with code
2 if invalid. `run`, `validate`, and `fetch` accept `--pipeline -` to read the document from
standard input. CropDeck passes arguments as separate values and the document on standard input;
it never constructs a shell command. A missing `--pipeline` on `fetch` still fetches all models.

## Pipeline format

```json
{
    "version": 1,
    "steps": [
        { "task": "remove_background", "model": "birefnet_lite", "point": { "x": 320, "y": 450 } },
        { "task": "trim", "margin": 8 },
        { "task": "upscale", "model": "realesr_animevideov3_x4", "tile_size": 512 },
        { "task": "save", "suffix": "_4x" },
        { "task": "resize", "mode": "fit", "width": 2048, "height": 2048 },
        { "task": "estimate_depth", "resolution": 518, "output_suffix": "_depth" },
        { "task": "transcribe", "prompt": "Describe the object.", "output_suffix": "" }
    ]
}
```

Unknown tasks, unknown fields, and unsupported versions are rejected before any image is opened.
Every field except `task` has a default.

| Task | Fields and defaults |
| --- | --- |
| `crop` | `x`, `y`, `width`, `height`, all required |
| `remove_background` | `model`: `birefnet_lite` (default), `isnet_general`, `isnet_anime`, `u2netp`; `point`: optional `{ "x", "y" }` in working image pixels |
| `trim` | `margin`: `0` |
| `upscale` | `model`: `realesr_animevideov3_x4` (default) or `realesr_general_x4v3`; `tile_size`: `512`; `tile_overlap`: `24` for the anime model and `40` for the general model, at most `tile_size` |
| `resize` | `mode`: `fit` with `width` and/or `height` and `allow_enlarge` (`false`); `fill` or `stretch` with both `width` and `height` |
| `estimate_depth` | `model`: `depth_anything_v2_small`; `resolution`: `518`; `output_suffix`: `_depth` |
| `transcribe` | `endpoint`: `http://localhost:8000/v1`; `model`: `google/gemma-4-26b-a4b-qat`; `prompt`: a dataset caption prompt; `system_prompt`: none; `max_tokens`: `1024`; `temperature`: `0.2`; `reasoning_effort`: `none`; `json_schema`: none; `max_image_edge`: `1024` (the image is flattened onto white and sent as JPEG); `timeout_seconds`: `300`; `output_suffix`: empty |
| `save` | `suffix`, default `_snapshot` |

`fit` keeps the aspect ratio inside the given bounds and never enlarges unless `allow_enlarge` is
set. `fill` crops the center to the target aspect ratio and produces exactly the requested size.
`stretch` resizes to exactly the requested size without preserving the aspect ratio.

`reasoning_effort` defaults to `none` because reasoning models such as Gemma 4 otherwise spend the
whole token budget thinking and return empty content. The pipeline reports that case as an error
that names the finish reason. A reply that stops because it reached `max_tokens` also fails the
step instead of saving a cut-off caption, so long captions and structured outputs need a larger
budget.

`json_schema` takes a JSON Schema object and requests structured output through the OpenAI
compatible `response_format` field with `strict` set, which LM Studio enforces during sampling.
The trimmed reply is then written to `<stem><output_suffix>.json` instead of a text file, and a
reply that is not valid JSON fails the step with the reply in the error. The prompt should
still describe the content that the schema asks for. Servers that implement strict mode as OpenAI
does also require every object in the schema to set `additionalProperties` to `false` and to list
all of its properties in `required`, as the comic example does.

The final working image is saved automatically. A `save` step writes an additional snapshot, and
an empty `save` suffix uses `_snapshot` to avoid duplicating the final image path. Two outputs of
the same job can never share a path, and no output may overwrite the input, even
through `..` components or symbolic links, because paths are compared after canonicalization.
`increment` moves an input-name collision to a free stem; duplicate step outputs are rejected
before any step runs. Output suffixes may not contain `/`, `\`, `:`, or NUL, so every output
stays in the output directory, and a document in which two steps write the same side output is
already rejected by `validate`. Claimed paths are remembered for
the whole invocation, so a later job cannot overwrite a side output of an earlier one either, and
with `--output-dir` two inputs that would produce the same output name, such as `a/page.png` and
`b/page.jpg`, are rejected before any job starts. Downloaded models are written with mode 0644 on
Unix so that a shared models directory stays readable.

## Examples

| File | Purpose |
| --- | --- |
| [`examples/isolate-and-upscale.json`](examples/isolate-and-upscale.json) | Pick one object by point, trim, upscale, fit to 2048 |
| [`examples/dataset-sample.json`](examples/dataset-sample.json) | Cut out, keep a 4x master, fill to 1024, add depth and a caption |
| [`examples/transcribe-text.json`](examples/transcribe-text.json) | Transcribe visible text with the local LLM |
| [`examples/transcribe-comic.json`](examples/transcribe-comic.json) | Transcribe comic text as JSON items with a kind, in reading order |

## Testing

`cargo test -p cropdeck-pipeline` runs the unit tests with fake inference sessions and a fake chat
client, so it needs neither models nor a network. The integration tests in `tests/real_models.rs`
run the real models against the images in `.test-asset` and are ignored by default. One of them
checks that ISNet anime reproduces the reference cutouts that rembg publishes for its anime
examples, which are expected in `.test-asset/reference` as `anime-girl-{1,2,3}.jpg` and
`anime-girl-{1,2,3}.out.png` from `https://github.com/danielgatis/rembg/tree/main/examples`:

```shell
cargo test --release -p cropdeck-pipeline --test real_models -- --ignored --test-threads=1
```

The transcription test additionally needs LM Studio serving `google/gemma-4-26b-a4b-qat` on port
8000.

## Documentation

| Document | Content |
| --- | --- |
| [Architecture](docs/architecture.md) | Components, data flow, CropDeck integration contract |
| [Models](docs/models.md) | Registered models, tensor contracts, measured performance, licenses |
| [Algorithms](docs/algorithms.md) | Mask handling, color bleed, tiling, resampling, depth quantization |
| [Inference engine](docs/engine_guide.md) | ONNX Runtime setup, threading, hardware acceleration status |
| [Roadmap](docs/roadmap.md) | Candidate tasks for future pipeline versions |
| [Model research](docs/research.md) | State of the art survey of low-resource models per task, September 2026 |
