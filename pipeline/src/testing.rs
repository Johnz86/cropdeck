use std::cell::{Ref, RefCell};
use std::time::Duration;

use crate::assets::ModelAsset;
use crate::error::PipelineError;
use crate::inference::{InferenceSession, ModelProvider, Tensor};
use crate::llm::{ChatClient, ChatRequest};

pub(crate) struct FnSession<F>(pub(crate) F);

impl<F> InferenceSession for FnSession<F>
where
    F: FnMut(Tensor) -> Result<Tensor, PipelineError>,
{
    fn run(&mut self, input: Tensor) -> Result<Tensor, PipelineError> {
        (self.0)(input)
    }
}

#[derive(Default)]
pub(crate) struct FakeModels {
    session: Option<Box<dyn InferenceSession>>,
    loaded: Vec<&'static str>,
}

impl FakeModels {
    pub(crate) fn with_session(session: impl InferenceSession + 'static) -> Self {
        Self {
            session: Some(Box::new(session)),
            ..Self::default()
        }
    }

    pub(crate) fn loaded(&self) -> &[&'static str] {
        &self.loaded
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

fn spatial_size(input: &Tensor) -> (usize, usize) {
    match *input.shape() {
        [.., height, width] => (height, width),
        _ => panic!("image tensors have spatial dimensions"),
    }
}

pub(crate) fn square_mask_session(side: usize) -> impl InferenceSession {
    FnSession(move |_input: Tensor| {
        let inside = |value: usize| (side / 4..3 * side / 4).contains(&value);
        let data = (0..side * side)
            .map(|index| {
                if inside(index % side) && inside(index / side) {
                    20.0
                } else {
                    -20.0
                }
            })
            .collect();
        Tensor::new(vec![1, 1, side, side], data)
    })
}

pub(crate) fn nearest_upscale_session(scale: usize) -> impl InferenceSession {
    FnSession(move |input: Tensor| {
        let (height, width) = spatial_size(&input);
        let (out_height, out_width) = (height * scale, width * scale);
        let data = input
            .data()
            .chunks_exact(height * width)
            .flat_map(|plane| {
                (0..out_height * out_width).map(move |index| {
                    let (x, y) = (index % out_width / scale, index / out_width / scale);
                    plane[y * width + x]
                })
            })
            .collect();
        Tensor::new(vec![1, 3, out_height, out_width], data)
    })
}

pub(crate) fn horizontal_ramp_session() -> impl InferenceSession {
    FnSession(|input: Tensor| {
        let (height, width) = spatial_size(&input);
        let data = (0..height * width)
            .map(|index| (index % width) as f32)
            .collect();
        Tensor::new(vec![1, height, width], data)
    })
}

pub(crate) struct FakeChat {
    reply: &'static str,
    requests: RefCell<Vec<(String, serde_json::Value)>>,
}

impl FakeChat {
    pub(crate) const fn replying(reply: &'static str) -> Self {
        Self {
            reply,
            requests: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn requests(&self) -> Ref<'_, Vec<(String, serde_json::Value)>> {
        self.requests.borrow()
    }
}

impl ChatClient for FakeChat {
    fn complete(
        &self,
        endpoint: &str,
        request: &ChatRequest<'_>,
        _timeout: Duration,
    ) -> Result<String, PipelineError> {
        let json = serde_json::to_value(request).expect("chat requests serialize");
        self.requests.borrow_mut().push((endpoint.to_owned(), json));
        Ok(self.reply.to_owned())
    }
}
