use std::time::Duration;

use crate::assets::ModelAsset;
use crate::error::PipelineError;
use crate::inference::{InferenceSession, ModelProvider, Tensor};
use crate::llm::{ChatClient, ChatRequest};

pub struct FnSession<F>(F);

impl<F> InferenceSession for FnSession<F>
where
    F: FnMut(Tensor) -> Result<Tensor, PipelineError>,
{
    fn run(&mut self, input: Tensor) -> Result<Tensor, PipelineError> {
        (self.0)(input)
    }
}

#[derive(Default)]
pub struct FakeModels {
    session: Option<Box<dyn InferenceSession>>,
    loaded: Vec<&'static str>,
}

impl FakeModels {
    pub fn with_session(session: impl InferenceSession + 'static) -> Self {
        Self {
            session: Some(Box::new(session)),
            ..Self::default()
        }
    }

    pub fn loaded(&self) -> Vec<&'static str> {
        self.loaded.clone()
    }
}

impl ModelProvider for FakeModels {
    fn session(
        &mut self,
        asset: &'static ModelAsset,
    ) -> Result<&mut dyn InferenceSession, PipelineError> {
        if !self.loaded.contains(&asset.name) {
            self.loaded.push(asset.name);
        }
        match self.session.as_mut() {
            Some(session) => Ok(session.as_mut()),
            None => Err(PipelineError::ModelMissing {
                path: asset.relative_path.into(),
            }),
        }
    }
}

pub fn square_mask_session(side: usize) -> impl InferenceSession {
    FnSession(move |_input: Tensor| {
        let data = (0..side * side)
            .map(|index| {
                let (x, y) = (index % side, index / side);
                let inside =
                    (side / 4..3 * side / 4).contains(&x) && (side / 4..3 * side / 4).contains(&y);
                if inside { 20.0 } else { -20.0 }
            })
            .collect();
        Ok(Tensor::new(vec![1, 1, side, side], data))
    })
}

pub fn nearest_upscale_session(scale: usize) -> impl InferenceSession {
    FnSession(move |input: Tensor| {
        let (height, width) = input.spatial_size().expect("image tensor");
        let (out_height, out_width) = (height * scale, width * scale);
        let data = (0..3)
            .flat_map(|channel| {
                let plane = &input.data()[channel * height * width..(channel + 1) * height * width];
                (0..out_height * out_width).map(move |index| {
                    let (x, y) = (index % out_width / scale, index / out_width / scale);
                    plane[y * width + x]
                })
            })
            .collect();
        Ok(Tensor::new(vec![1, 3, out_height, out_width], data))
    })
}

pub fn horizontal_ramp_session() -> impl InferenceSession {
    FnSession(|input: Tensor| {
        let (height, width) = input.spatial_size().expect("image tensor");
        let data = (0..height * width)
            .map(|index| (index % width) as f32)
            .collect();
        Ok(Tensor::new(vec![1, height, width], data))
    })
}

pub struct FakeChat {
    reply: &'static str,
}

impl FakeChat {
    pub const fn replying(reply: &'static str) -> Self {
        Self { reply }
    }
}

impl ChatClient for FakeChat {
    fn complete(
        &self,
        _endpoint: &str,
        _request: &ChatRequest<'_>,
        _timeout: Duration,
    ) -> Result<String, PipelineError> {
        Ok(self.reply.to_owned())
    }
}
