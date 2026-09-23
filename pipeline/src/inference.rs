use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use rayon::prelude::*;

use crate::assets::ModelAsset;
use crate::error::PipelineError;
use crate::geometry::BoundingBox;

#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    shape: Vec<usize>,
    data: Vec<f32>,
}

impl Tensor {
    pub fn new(shape: Vec<usize>, data: Vec<f32>) -> Result<Self, PipelineError> {
        if shape.iter().product::<usize>() != data.len() {
            return Err(PipelineError::InvalidTensor {
                shape: shape
                    .iter()
                    .map(|&dim| i64::try_from(dim).unwrap_or(i64::MAX))
                    .collect(),
                elements: data.len(),
            });
        }
        Ok(Self { shape, data })
    }

    fn from_ort_parts(shape: &[i64], data: &[f32]) -> Result<Self, PipelineError> {
        let dims: Option<Vec<usize>> = shape.iter().map(|&dim| usize::try_from(dim).ok()).collect();
        let invalid = || PipelineError::InvalidTensor {
            shape: shape.to_vec(),
            elements: data.len(),
        };
        Self::new(dims.ok_or_else(invalid)?, data.to_vec())
    }

    #[must_use]
    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    #[must_use]
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    pub(crate) fn plane(
        &self,
        model: &'static str,
        height: usize,
        width: usize,
    ) -> Result<&[f32], PipelineError> {
        match self.shape.as_slice() {
            [leading @ .., h, w]
                if *h == height && *w == width && leading.iter().all(|&dim| dim == 1) =>
            {
                Ok(&self.data)
            }
            _ => Err(PipelineError::UnexpectedTensorShape {
                model,
                expected: "a single plane matching the model input size",
                actual: self.shape.clone(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Normalization {
    mean: [f32; 3],
    std: [f32; 3],
}

impl Normalization {
    pub(crate) const UNIT_RANGE: Self = Self {
        mean: [0.0; 3],
        std: [1.0; 3],
    };

    pub(crate) const IMAGENET: Self = Self {
        mean: [0.485, 0.456, 0.406],
        std: [0.229, 0.224, 0.225],
    };

    pub(crate) const IMAGENET_MEAN_ONLY: Self = Self {
        mean: [0.485, 0.456, 0.406],
        std: [1.0; 3],
    };
}

pub(crate) fn region_to_nchw(
    image: &RgbaImage,
    region: BoundingBox,
    normalization: Normalization,
) -> Tensor {
    let (width, height) = (region.width as usize, region.height as usize);
    let (left, top) = (region.x as usize, region.y as usize);
    let source_stride = image.width() as usize * 4;
    let plane_len = width * height;
    let mut data = vec![0.0f32; 3 * plane_len];
    data.par_chunks_mut(plane_len)
        .enumerate()
        .for_each(|(channel, plane)| {
            let scale = 1.0 / (255.0 * normalization.std[channel]);
            let offset = normalization.mean[channel] / normalization.std[channel];
            plane
                .par_chunks_mut(width)
                .enumerate()
                .for_each(|(row, values)| {
                    let start = (top + row) * source_stride + left * 4;
                    let pixels = image.as_raw()[start..start + width * 4].as_chunks::<4>().0;
                    for (value, pixel) in values.iter_mut().zip(pixels) {
                        *value = f32::from(pixel[channel]) * scale - offset;
                    }
                });
        });
    Tensor {
        shape: vec![1, 3, height, width],
        data,
    }
}

pub(crate) fn image_to_nchw(image: &RgbaImage, normalization: Normalization) -> Tensor {
    let region = BoundingBox::new(0, 0, image.width(), image.height());
    region_to_nchw(image, region, normalization)
}

pub(crate) fn unit_to_byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

pub(crate) fn value_range(values: impl ParallelIterator<Item = f32>) -> (f32, f32) {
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
        let session = Session::builder()?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(ort::Error::from)?
            .with_intra_threads(num_cpus::get_physical())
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
        Tensor::from_ort_parts(shape, data)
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
    use image::Rgba;
    use tempfile::TempDir;

    use super::*;

    fn assert_close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (actual, expected) in actual.iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
        }
    }

    #[test]
    fn image_to_nchw_writes_planar_normalized_channels() {
        let image = RgbaImage::from_raw(2, 1, vec![255, 0, 51, 7, 0, 255, 102, 9]).expect("valid");

        let tensor = image_to_nchw(&image, Normalization::UNIT_RANGE);

        assert_eq!(tensor.shape(), &[1, 3, 1, 2]);
        assert_close(tensor.data(), &[1.0, 0.0, 0.0, 1.0, 0.2, 0.4]);
    }

    #[test]
    fn region_to_nchw_reads_only_the_region() {
        let image = RgbaImage::from_fn(4, 3, |x, y| Rgba([(x * 10 + y) as u8, 0, 0, 255]));

        let tensor = region_to_nchw(
            &image,
            BoundingBox::new(1, 1, 2, 2),
            Normalization::UNIT_RANGE,
        );

        assert_eq!(tensor.shape(), &[1, 3, 2, 2]);
        let expected: Vec<f32> = [11.0, 21.0, 12.0, 22.0].iter().map(|v| v / 255.0).collect();
        assert_close(&tensor.data()[..4], &expected);
    }

    #[test]
    fn image_to_nchw_applies_mean_and_std() {
        let image = RgbaImage::from_pixel(1, 1, Rgba([255, 255, 255, 255]));

        let tensor = image_to_nchw(&image, Normalization::IMAGENET);

        assert_close(&tensor.data()[..1], &[(1.0 - 0.485) / 0.229]);
    }

    #[test]
    fn tensor_rejects_inconsistent_and_negative_shapes() {
        assert!(matches!(
            Tensor::new(vec![2, 2], vec![0.0; 3]),
            Err(PipelineError::InvalidTensor { elements: 3, .. })
        ));
        assert!(matches!(
            Tensor::from_ort_parts(&[-1, 4], &[0.0; 4]),
            Err(PipelineError::InvalidTensor { .. })
        ));
        assert!(Tensor::from_ort_parts(&[1, 4], &[0.0; 4]).is_ok());
    }

    #[test]
    fn plane_accepts_unit_leading_dimensions_only() {
        let planar = Tensor::new(vec![1, 1, 2, 2], vec![0.0; 4]).expect("valid");
        let multi_channel = Tensor::new(vec![1, 2, 1, 2], vec![0.0; 4]).expect("valid");

        assert_eq!(planar.plane("test", 2, 2).map(<[f32]>::len).ok(), Some(4));
        assert!(planar.plane("test", 4, 1).is_err());
        assert!(matches!(
            multi_channel.plane("test", 1, 2),
            Err(PipelineError::UnexpectedTensorShape { .. })
        ));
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
        let dir = TempDir::new().expect("temp dir");
        let mut provider = OnnxModelProvider::new(dir.path().to_path_buf());

        let error = provider
            .session(&crate::assets::U2NETP)
            .err()
            .expect("missing model must fail");

        assert!(matches!(error, PipelineError::ModelMissing { .. }));
    }
}
