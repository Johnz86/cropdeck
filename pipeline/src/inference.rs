use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::thread;

use image::RgbImage;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use rayon::prelude::*;

use crate::assets::ModelAsset;
use crate::error::PipelineError;

#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    shape: Vec<usize>,
    data: Vec<f32>,
}

impl Tensor {
    #[must_use]
    pub fn new(shape: Vec<usize>, data: Vec<f32>) -> Self {
        assert_eq!(
            shape.iter().product::<usize>(),
            data.len(),
            "tensor shape must describe exactly the supplied elements"
        );
        Self { shape, data }
    }

    #[must_use]
    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    #[must_use]
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    #[must_use]
    pub fn spatial_size(&self) -> Option<(usize, usize)> {
        match self.shape.as_slice() {
            [.., height, width] => Some((*height, *width)),
            _ => None,
        }
    }

    #[must_use]
    pub fn single_plane(&self) -> Option<&[f32]> {
        let (height, width) = self.spatial_size()?;
        let leading_dims_are_unit = self.shape[..self.shape.len() - 2]
            .iter()
            .all(|&dim| dim == 1);
        leading_dims_are_unit.then(|| &self.data[..height * width])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Normalization {
    mean: [f32; 3],
    std: [f32; 3],
}

impl Normalization {
    pub const UNIT_RANGE: Self = Self {
        mean: [0.0; 3],
        std: [1.0; 3],
    };

    pub const IMAGENET: Self = Self {
        mean: [0.485, 0.456, 0.406],
        std: [0.229, 0.224, 0.225],
    };

    pub const IMAGENET_MEAN_ONLY: Self = Self {
        mean: [0.485, 0.456, 0.406],
        std: [1.0; 3],
    };
}

#[must_use]
pub fn rgb_to_nchw(image: &RgbImage, normalization: Normalization) -> Tensor {
    let (width, height) = image.dimensions();
    let plane_len = width as usize * height as usize;
    let mut data = vec![0.0f32; 3 * plane_len];
    data.par_chunks_mut(plane_len.max(1))
        .enumerate()
        .for_each(|(channel, plane)| {
            let scale = 1.0 / (255.0 * normalization.std[channel]);
            let offset = normalization.mean[channel] / normalization.std[channel];
            plane
                .iter_mut()
                .zip(image.as_raw().as_chunks::<3>().0)
                .for_each(|(value, pixel)| *value = f32::from(pixel[channel]) * scale - offset);
        });
    Tensor::new(vec![1, 3, height as usize, width as usize], data)
}

#[must_use]
pub fn unit_to_byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[must_use]
pub fn value_range(values: impl ParallelIterator<Item = f32>) -> (f32, f32) {
    values
        .fold(
            || (f32::INFINITY, f32::NEG_INFINITY),
            |(low, high), value| (low.min(value), high.max(value)),
        )
        .reduce(
            || (f32::INFINITY, f32::NEG_INFINITY),
            |(low_a, high_a), (low_b, high_b)| (low_a.min(low_b), high_a.max(high_b)),
        )
}

pub trait InferenceSession {
    fn run(&mut self, input: Tensor) -> Result<Tensor, PipelineError>;
}

pub trait ModelProvider {
    fn session(
        &mut self,
        asset: &'static ModelAsset,
    ) -> Result<&mut dyn InferenceSession, PipelineError>;
}

struct OnnxSession {
    session: Session,
    input_name: String,
}

impl OnnxSession {
    fn load(path: &Path) -> Result<Self, PipelineError> {
        if !path.is_file() {
            return Err(PipelineError::ModelMissing {
                path: path.to_path_buf(),
            });
        }
        let threads = thread::available_parallelism().map_or(1, |count| count.get());
        let session = Session::builder()?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(ort::Error::from)?
            .with_intra_threads(threads)
            .map_err(ort::Error::from)?
            .commit_from_file(path)?;
        let input_name = session
            .inputs()
            .first()
            .map(|outlet| outlet.name().to_owned())
            .ok_or_else(|| ort::Error::new("model declares no inputs"))?;
        Ok(Self {
            session,
            input_name,
        })
    }
}

impl InferenceSession for OnnxSession {
    fn run(&mut self, input: Tensor) -> Result<Tensor, PipelineError> {
        let value = ort::value::Tensor::from_array((input.shape, input.data))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => value])?;
        let (shape, data) = outputs[0].try_extract_tensor::<f32>()?;
        let shape = shape
            .iter()
            .map(|&dim| usize::try_from(dim).unwrap_or_default())
            .collect();
        Ok(Tensor::new(shape, data.to_vec()))
    }
}

pub struct OnnxModelProvider {
    models_dir: PathBuf,
    sessions: HashMap<&'static str, OnnxSession>,
}

impl OnnxModelProvider {
    #[must_use]
    pub fn new(models_dir: PathBuf) -> Self {
        Self {
            models_dir,
            sessions: HashMap::new(),
        }
    }
}

impl ModelProvider for OnnxModelProvider {
    fn session(
        &mut self,
        asset: &'static ModelAsset,
    ) -> Result<&mut dyn InferenceSession, PipelineError> {
        let session = match self.sessions.entry(asset.name) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                tracing::info!(model = asset.name, "loading model");
                entry.insert(OnnxSession::load(
                    &self.models_dir.join(asset.relative_path),
                )?)
            }
        };
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_to_nchw_writes_planar_normalized_channels() {
        let image = RgbImage::from_raw(2, 1, vec![255, 0, 51, 0, 255, 102]).expect("valid buffer");

        let tensor = rgb_to_nchw(&image, Normalization::UNIT_RANGE);

        assert_eq!(tensor.shape(), &[1, 3, 1, 2]);
        let expected = [1.0, 0.0, 0.0, 1.0, 0.2, 0.4];
        tensor
            .data()
            .iter()
            .zip(expected)
            .for_each(|(actual, expected)| assert!((actual - expected).abs() < 1e-6));
    }

    #[test]
    fn rgb_to_nchw_applies_mean_and_std() {
        let image = RgbImage::from_pixel(1, 1, image::Rgb([255, 255, 255]));

        let tensor = rgb_to_nchw(&image, Normalization::IMAGENET);

        let expected_red = (1.0 - 0.485) / 0.229;
        assert!((tensor.data()[0] - expected_red).abs() < 1e-5);
    }

    #[test]
    fn single_plane_accepts_unit_leading_dimensions_only() {
        let planar = Tensor::new(vec![1, 1, 2, 2], vec![0.0; 4]);
        let multi_channel = Tensor::new(vec![1, 2, 1, 2], vec![0.0; 4]);

        assert_eq!(planar.single_plane().map(<[f32]>::len), Some(4));
        assert!(multi_channel.single_plane().is_none());
        assert_eq!(planar.spatial_size(), Some((2, 2)));
    }

    #[test]
    fn unit_to_byte_rounds_and_clamps() {
        assert_eq!(unit_to_byte(-0.5), 0);
        assert_eq!(unit_to_byte(0.5), 128);
        assert_eq!(unit_to_byte(1.7), 255);
    }

    #[test]
    fn value_range_finds_extremes_and_handles_empty_input() {
        let values = vec![3.0f32, -1.5, 8.25, 0.0];

        assert_eq!(value_range(values.into_par_iter()), (-1.5, 8.25));
        assert_eq!(
            value_range(Vec::<f32>::new().into_par_iter()),
            (f32::INFINITY, f32::NEG_INFINITY)
        );
    }

    #[test]
    fn missing_model_file_reports_fetch_hint() {
        let mut provider = OnnxModelProvider::new(PathBuf::from("does-not-exist"));

        let error = provider
            .session(&crate::assets::U2NETP)
            .err()
            .expect("missing model must fail");

        assert!(matches!(error, PipelineError::ModelMissing { .. }));
    }

    #[test]
    #[should_panic(expected = "tensor shape must describe exactly the supplied elements")]
    fn tensor_rejects_mismatched_shape() {
        let _ = Tensor::new(vec![2, 2], vec![0.0; 3]);
    }
}
