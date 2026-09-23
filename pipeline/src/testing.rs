use crate::assets::ModelAsset;
use crate::error::PipelineError;
use crate::inference::{InferenceSession, ModelProvider, Tensor};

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
