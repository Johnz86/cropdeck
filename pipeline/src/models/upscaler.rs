use std::path::{Path, PathBuf};

use image::RgbImage;
use image::imageops::{FilterType, resize};

use crate::error::PipelineError;
use crate::models::SuperResolutionModel;

#[derive(Debug, Clone)]
pub struct NeuralUpscaler {
    model_path: PathBuf,
    scale: u32,
}

impl NeuralUpscaler {
    pub fn new<P: AsRef<Path>>(model_path: P, scale: u32) -> Self {
        Self {
            model_path: model_path.as_ref().to_path_buf(),
            scale,
        }
    }

    #[must_use]
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }
}

impl SuperResolutionModel for NeuralUpscaler {
    fn upscale(&self, input: &RgbImage) -> Result<RgbImage, PipelineError> {
        let (width, height) = input.dimensions();
        let target_width = width.saturating_mul(self.scale);
        let target_height = height.saturating_mul(self.scale);

        #[cfg(feature = "onnx")]
        {
            if self.model_path.exists() {
                return run_onnx_srvggnet(&self.model_path, input, self.scale);
            }
        }

        Ok(resize(
            input,
            target_width,
            target_height,
            FilterType::Lanczos3,
        ))
    }

    fn scale_factor(&self) -> u32 {
        self.scale
    }
}

#[cfg(feature = "onnx")]
fn run_onnx_srvggnet(
    model_path: &Path,
    input: &RgbImage,
    scale: u32,
) -> Result<RgbImage, PipelineError> {
    use ort::session::Session;
    use ort::value::Tensor;

    let mut session = Session::builder()
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?
        .commit_from_file(model_path)
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let (width, height) = input.dimensions();
    let num_pixels = (width * height) as usize;
    let mut data = vec![0.0f32; 3 * num_pixels];

    for y in 0..height {
        for x in 0..width {
            let pixel = input.get_pixel(x, y);
            let idx = (y * width + x) as usize;
            data[idx] = pixel[0] as f32 / 255.0;
            data[num_pixels + idx] = pixel[1] as f32 / 255.0;
            data[2 * num_pixels + idx] = pixel[2] as f32 / 255.0;
        }
    }

    let input_value = Tensor::from_array(([1, 3, height as usize, width as usize], data))
        .map_err(|e| PipelineError::OnnxRuntime(e.to_string()))?;

    let outputs = session
        .run(ort::inputs!["input" => input_value])
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let (_shape, output_slice) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|err| PipelineError::OnnxRuntime(err.to_string()))?;

    let out_height = height * scale;
    let out_width = width * scale;
    let out_pixels = (out_width * out_height) as usize;
    let mut output_image = RgbImage::new(out_width, out_height);

    for y in 0..out_height {
        for x in 0..out_width {
            let idx = (y * out_width + x) as usize;
            let r = (output_slice[idx].clamp(0.0, 1.0) * 255.0) as u8;
            let g = (output_slice[out_pixels + idx].clamp(0.0, 1.0) * 255.0) as u8;
            let b = (output_slice[2 * out_pixels + idx].clamp(0.0, 1.0) * 255.0) as u8;
            output_image.put_pixel(x, y, image::Rgb([r, g, b]));
        }
    }

    Ok(output_image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_neural_upscaler_dimensions() {
        let upscaler = NeuralUpscaler::new("dummy.onnx", 4);
        let input = RgbImage::new(10, 20);

        let output = upscaler.upscale(&input).expect("upscaling succeeded");
        assert_eq!(output.dimensions(), (40, 80));
    }
}
