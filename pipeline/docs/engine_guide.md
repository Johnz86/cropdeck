# Rust ML Inference Engines Evaluation & Setup Guide

## 1. Overview

Executing neural networks in Rust requires balancing execution speed, hardware acceleration support, operational complexity, and binary footprint. This guide evaluates the leading Rust machine learning engines and outlines setup instructions for ONNX Runtime integration.

---

## 2. Engine Evaluation Matrix

| Framework | Rust Crates | Hardware Backends | ONNX Operator Compatibility | Native C++ Dependencies | Recommended For |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **ONNX Runtime (`ort`)** | `ort = "2.0.0-rc.13"` | DirectML, CUDA, TensorRT, CoreML, OpenVINO, CPU | Complete (Official standard) | Yes (`onnxruntime.dll` / `.so`, ~30MB) | **Production Deployment** (DirectML on Windows, CUDA/CPU on Linux) |
| **Tract** | `tract = "0.23"` | Pure CPU (AVX2, NEON SIMD) | High for basic CNNs; partial for ViTs | **None** (100% pure safe Rust) | Standalone CPU-only super-resolution |
| **Candle** | `candle-core = "0.8"` | CUDA, Metal, CPU | Experimental via `candle-onnx` | None (Pure Rust) | Custom SafeTensors pipelines |
| **Burn** | `burn = "0.16"` | WGPU, LibTorch, Candle, CPU | Via `burn-import` code generation | None (Pure Rust WGPU) | Long-term unified Rust deep learning |

---

## 3. Why `ort` is the Primary Choice

### 3.1 DirectML Acceleration on Windows
CropDeck's primary workstation target is Windows x64. DirectML provides native GPU acceleration across all DirectX 12 compliant graphics hardware (Intel Arc, AMD Radeon, NVIDIA GeForce):
- Does not require CUDA SDK, cuDNN, or developer driver toolkits.
- Executes out of the box on standard consumer systems.

### 3.2 Vision Transformer & Deformable Convolution Support
Modern segmentation models (MobileSAM and BiRefNet-lite) utilize dynamic shapes, multi-head attention blocks, and deformable convolutions. Pure Rust engines (`tract`) currently lack support for these advanced operator sets, whereas `ort` supports them natively.

---

## 4. `ort` Configuration & Dependency Management

### 4.1 Cargo Configuration

In `pipeline/Cargo.toml`:

```toml
[dependencies]
# Base dependencies
image = { version = "0.25.10", default-features = false, features = ["png", "jpeg"] }
ndarray = "0.15"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
thiserror = "2.0"
anyhow = "1.0"
clap = { version = "4.5", features = ["derive"] }

# ONNX Runtime dependency (gated behind 'onnx' feature)
ort = { version = "2.0.0-rc.13", optional = true, default-features = false, features = [
    "std",
    "ndarray",
    "download-binaries",
    "copy-dylibs"
] }

[features]
default = []
onnx = ["dep:ort"]
directml = ["onnx", "ort/directml"]
cuda = ["onnx", "ort/cuda"]
```

### 4.2 Handling Dynamic Libraries (`download-binaries` vs System)

- **Development / Standalone**: The `download-binaries` feature automatically downloads pre-built ONNX Runtime shared libraries matching the target platform during `cargo build` and copies them to the target executable directory via `copy-dylibs`.
- **System-Linked (Distribution)**: Setting `default-features = false` and `features = ["load-dynamic"]` allows the binary to load a system-installed `onnxruntime.so` / `onnxruntime.dll` at runtime without embedding or bundling.

---

## 5. Session Construction Pattern in Safe Rust

The following pattern creates an optimized `ort` session with automatic fallback from GPU to CPU:

```rust
use std::path::Path;
use anyhow::{Context, Result};
use ort::{Session, GraphOptimizationLevel};

pub fn create_session(model_path: &Path) -> Result<Session> {
    let mut builder = Session::builder()
        .context("failed to create session builder")?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .context("failed to set optimization level")?
        .with_intra_threads(num_cpus::get())
        .context("failed to configure worker threads")?;

    #[cfg(feature = "directml")]
    {
        builder = builder
            .with_execution_providers([ort::DirectMLExecutionProvider::default()])
            .context("failed to register DirectML provider")?;
    }

    #[cfg(feature = "cuda")]
    {
        builder = builder
            .with_execution_providers([ort::CUDAExecutionProvider::default()])
            .context("failed to register CUDA provider")?;
    }

    builder.commit_from_file(model_path)
        .with_context(|| format!("failed to load model from {}", model_path.display()))
}
```

---

## 6. Pure-Rust CPU Fallback with `tract`

For headless servers or environments where native dynamic libraries cannot be loaded, `tract` can be used strictly for the super-resolution stage:

```rust
use tract::prelude::*;

pub fn run_tract_sr(model_path: &std::path::Path, input_array: tract_ndarray::Array4<f32>) -> TractResult<tract_ndarray::Array4<f32>> {
    let model = tract::onnx()
        .load(model_path)?
        .into_model()?;

    let runtime = tract::runtime_for_name("default")?;
    let runnable = runtime.prepare(model)?;

    let outputs = runnable.run(tvec![input_array.into()])?;
    let output_view = outputs[0].to_array_view::<f32>()?;
    Ok(output_view.to_owned())
}
```
