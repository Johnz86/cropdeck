use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use image::RgbaImage;
use serde::Serialize;

use crate::error::PipelineError;
use crate::imaging::{
    crop, ensure_parent_dir, load_rgba, save_gray16, save_rgba, trim_transparent,
};
use crate::inference::ModelProvider;
use crate::llm::ChatClient;
use crate::spec::{PipelineSpec, Step};
use crate::tasks::background::remove_background;
use crate::tasks::depth::estimate_depth;
use crate::tasks::resize::resize;
use crate::tasks::transcribe::transcribe;
use crate::tasks::upscale::upscale;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobReport {
    pub input: PathBuf,
    pub outputs: Vec<PathBuf>,
    pub elapsed_ms: u128,
}

pub struct Pipeline<'a> {
    spec: &'a PipelineSpec,
    models: &'a mut dyn ModelProvider,
    chat: &'a dyn ChatClient,
}

impl<'a> Pipeline<'a> {
    pub fn new(
        spec: &'a PipelineSpec,
        models: &'a mut dyn ModelProvider,
        chat: &'a dyn ChatClient,
    ) -> Self {
        Self { spec, models, chat }
    }

    pub fn run(&mut self, input: &Path, output: &Path) -> Result<JobReport, PipelineError> {
        let started = Instant::now();
        let mut outputs = OutputSet::new(input, output)?;
        let mut image = load_rgba(input)?;
        for step in self.spec.steps() {
            let step_started = Instant::now();
            image = self.apply(step, image, &mut outputs)?;
            tracing::info!(
                task = step.name(),
                width = image.width(),
                height = image.height(),
                elapsed_ms = step_started.elapsed().as_millis(),
                "step finished"
            );
        }
        save_rgba(&image, &outputs.claim_final()?)?;
        Ok(JobReport {
            input: input.to_path_buf(),
            outputs: outputs.written,
            elapsed_ms: started.elapsed().as_millis(),
        })
    }

    fn apply(
        &mut self,
        step: &Step,
        image: RgbaImage,
        outputs: &mut OutputSet,
    ) -> Result<RgbaImage, PipelineError> {
        match step {
            Step::Crop(bounds) => crop(&image, *bounds),
            Step::RemoveBackground(settings) => remove_background(&image, settings, self.models),
            Step::Trim(settings) => trim_transparent(&image, settings.margin()),
            Step::Upscale(settings) => upscale(&image, settings, self.models),
            Step::Resize(settings) => resize(&image, settings),
            Step::EstimateDepth(settings) => {
                let depth = estimate_depth(&image, settings, self.models)?;
                save_gray16(&depth, &outputs.claim(settings.output_suffix(), "png")?)?;
                Ok(image)
            }
            Step::Transcribe(settings) => {
                let text = transcribe(&image, settings, self.chat)?;
                write_text(&outputs.claim(settings.output_suffix(), "txt")?, &text)?;
                Ok(image)
            }
            Step::Save(settings) => {
                let extension = outputs.image_extension();
                save_rgba(&image, &outputs.claim(settings.suffix(), &extension)?)?;
                Ok(image)
            }
        }
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), PipelineError> {
    ensure_parent_dir(path)?;
    fs::write(path, format!("{text}\n")).map_err(|source| PipelineError::Io {
        path: path.to_path_buf(),
        source,
    })
}

struct OutputSet {
    input: PathBuf,
    final_output: PathBuf,
    written: Vec<PathBuf>,
}

impl OutputSet {
    fn new(input: &Path, output: &Path) -> Result<Self, PipelineError> {
        let absolute = |path: &Path| {
            std::path::absolute(path).map_err(|source| PipelineError::Io {
                path: path.to_path_buf(),
                source,
            })
        };
        let input = absolute(input)?;
        let final_output = absolute(output)?;
        if input == final_output {
            return Err(PipelineError::OutputCollision(output.to_path_buf()));
        }
        Ok(Self {
            input,
            final_output,
            written: Vec::new(),
        })
    }

    fn image_extension(&self) -> String {
        self.final_output.extension().map_or_else(
            || String::from("png"),
            |ext| ext.to_string_lossy().into_owned(),
        )
    }

    fn sibling(&self, suffix: &str, extension: &str) -> PathBuf {
        let stem = self
            .final_output
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.final_output
            .with_file_name(format!("{stem}{suffix}.{extension}"))
    }

    fn claim(&mut self, suffix: &str, extension: &str) -> Result<PathBuf, PipelineError> {
        let path = self.sibling(suffix, extension);
        if path == self.final_output {
            return Err(PipelineError::OutputCollision(path));
        }
        self.register(path)
    }

    fn claim_final(&mut self) -> Result<PathBuf, PipelineError> {
        self.register(self.final_output.clone())
    }

    fn register(&mut self, path: PathBuf) -> Result<PathBuf, PipelineError> {
        if path == self.input || self.written.contains(&path) {
            return Err(PipelineError::OutputCollision(path));
        }
        self.written.push(path.clone());
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use image::Rgba;
    use tempfile::TempDir;

    use super::*;
    use crate::testing::{
        FakeChat, FakeModels, horizontal_ramp_session, nearest_upscale_session, square_mask_session,
    };

    fn write_input(dir: &TempDir, width: u32, height: u32) -> PathBuf {
        let path = dir.path().join("input.png");
        RgbaImage::from_pixel(width, height, Rgba([120, 80, 40, 255]))
            .save(&path)
            .expect("input written");
        path
    }

    fn run(
        spec: &str,
        models: &mut FakeModels,
        input: &Path,
        output: &Path,
    ) -> Result<JobReport, PipelineError> {
        let spec = PipelineSpec::from_json(spec).expect("valid spec");
        let chat = FakeChat::replying("a potion bottle");
        Pipeline::new(&spec, models, &chat).run(input, output)
    }

    fn file_names(report: &JobReport) -> Vec<String> {
        report
            .outputs
            .iter()
            .map(|path| {
                path.file_name()
                    .expect("file name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn executes_image_steps_in_order() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 40, 20);
        let output = dir.path().join("out").join("result.png");
        let mut models = FakeModels::with_session(square_mask_session(1024));
        let spec = r#"{"version":1,"steps":[
            {"task":"remove_background"},
            {"task":"save","suffix":"_cutout"},
            {"task":"trim"}
        ]}"#;

        let report = run(spec, &mut models, &input, &output).expect("pipeline succeeds");

        assert_eq!(file_names(&report), vec!["result_cutout.png", "result.png"]);
        let cutout = image::open(&report.outputs[0]).expect("snapshot");
        let trimmed = image::open(&output).expect("final");
        assert_eq!((cutout.width(), cutout.height()), (40, 20));
        assert!((20..40).contains(&trimmed.width()) && (10..20).contains(&trimmed.height()));
    }

    #[test]
    fn upscale_step_enlarges_working_image() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 10, 6);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::with_session(nearest_upscale_session(4));

        run(
            r#"{"version":1,"steps":[{"task":"upscale"}]}"#,
            &mut models,
            &input,
            &output,
        )
        .expect("pipeline succeeds");

        let upscaled = image::open(&output).expect("final");
        assert_eq!((upscaled.width(), upscaled.height()), (40, 24));
        assert_eq!(models.loaded(), vec!["realesr-animevideov3-x4"]);
    }

    #[test]
    fn resize_step_downscales_working_image() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 40, 20);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();
        let spec = r#"{"version":1,"steps":[{"task":"resize","mode":"fit","width":16}]}"#;

        run(spec, &mut models, &input, &output).expect("pipeline succeeds");

        let resized = image::open(&output).expect("final");
        assert_eq!((resized.width(), resized.height()), (16, 8));
    }

    #[test]
    fn depth_step_writes_sixteen_bit_side_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 28, 28);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::with_session(horizontal_ramp_session());
        let spec = r#"{"version":1,"steps":[{"task":"estimate_depth","resolution":28}]}"#;

        let report = run(spec, &mut models, &input, &output).expect("pipeline succeeds");

        assert_eq!(file_names(&report), vec!["result_depth.png", "result.png"]);
        let depth = image::open(&report.outputs[0]).expect("depth map");
        assert_eq!(depth.color(), image::ColorType::L16);
    }

    #[test]
    fn transcribe_step_writes_caption_next_to_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 8, 8);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();
        let spec = r#"{"version":1,"steps":[
            {"task":"transcribe"},
            {"task":"transcribe","output_suffix":"_text"}
        ]}"#;

        let report = run(spec, &mut models, &input, &output).expect("pipeline succeeds");

        assert_eq!(
            file_names(&report),
            vec!["result.txt", "result_text.txt", "result.png"]
        );
        let caption = fs::read_to_string(&report.outputs[0]).expect("caption");
        assert_eq!(caption, "a potion bottle\n");
    }

    #[test]
    fn refuses_to_overwrite_input() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let mut models = FakeModels::default();

        let result = run(r#"{"version":1,"steps":[]}"#, &mut models, &input, &input);

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
    }

    #[test]
    fn refuses_colliding_side_outputs() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();
        let spec = r#"{"version":1,"steps":[
            {"task":"save","suffix":"_a"},
            {"task":"save","suffix":"_a"}
        ]}"#;

        let result = run(spec, &mut models, &input, &output);

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
    }

    #[test]
    fn crop_errors_propagate() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();
        let spec = r#"{"version":1,"steps":[{"task":"crop","x":2,"y":2,"width":4,"height":4}]}"#;

        let result = run(spec, &mut models, &input, &output);

        assert!(matches!(result, Err(PipelineError::CropOutOfBounds { .. })));
        assert!(!output.exists());
    }

    #[test]
    fn jpeg_outputs_are_flattened() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 6, 6);
        let output = dir.path().join("result.jpg");
        let mut models = FakeModels::default();

        run(r#"{"version":1,"steps":[]}"#, &mut models, &input, &output)
            .expect("pipeline succeeds");

        assert_eq!(
            image::open(&output).expect("jpeg").color(),
            image::ColorType::Rgb8
        );
    }
}
