# Inference Engine

## ONNX Runtime through `ort`

The pipeline uses [`ort`](https://crates.io/crates/ort) 2.0.0-rc.13 with ONNX Runtime 1.28. The
crate is configured with `download-binaries` and `copy-dylibs`, so `cargo build` downloads the
prebuilt runtime for the target and copies the shared library next to the executable. No system
installation is required for development.

ONNX Runtime was chosen over pure Rust engines because BiRefNet uses Swin transformer blocks and
Depth Anything uses a ViT encoder. `tract` and `candle-onnx` do not reliably support those
operator sets, while ONNX Runtime runs every registered model unchanged.

## Session configuration

Each session is created with graph optimization level 3 and as many intra-op threads as the
machine reports through `available_parallelism`. Sessions are cached per model by
`OnnxModelProvider`, so later steps and inputs reuse them. Jobs within one invocation run
sequentially, since a single session already saturates all cores and running models side by side
would only compete for them.

## Hardware acceleration

The pipeline currently runs on the CPU on every platform. The prebuilt ONNX Runtime packages that
`ort` downloads provide CUDA and TensorRT only for x86_64 Linux and Windows, and DirectML only for
Windows. They provide no GPU execution provider for aarch64 Linux, so on NVIDIA GB10 systems a
GPU build would require a locally compiled ONNX Runtime with the CUDA provider, linked through the
`ORT_LIB_LOCATION` environment variable. Adding execution providers is a matter of registering
them on the session builder in `inference.rs` behind cargo features. The CPU timings in
[models.md](models.md) already fit interactive post processing of single exports.

## HTTP

Model downloads and LLM requests share one `ureq` agent configured with the platform TLS
implementation, which is the same TLS stack `ort` already links for its runtime download. HTTP
status codes are returned instead of raised, so an error from the LLM server is reported together
with its response body.
