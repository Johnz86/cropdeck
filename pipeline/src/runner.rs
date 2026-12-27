use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use image::{ImageFormat, RgbaImage};
use serde::{Serialize, Serializer};

use crate::error::PipelineError;
use crate::imaging::{crop, load_rgba, save_gray16, save_rgba, trim_transparent};
use crate::inference::ModelProvider;
use crate::llm::ChatClient;
use crate::spec::{PipelineSpec, Step};
use crate::staging::staging_file;
use crate::tasks::background::remove_background;
use crate::tasks::depth::estimate_depth;
use crate::tasks::resize::resize;
use crate::tasks::transcribe::transcribe;
use crate::tasks::upscale::upscale;

const CREATED_FILE_MODE: u32 = 0o666;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobReport {
    pub input: PathBuf,
    pub outputs: Vec<PathBuf>,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum OnExists {
    #[default]
    Fail,
    Increment,
    Overwrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RunEvent {
    JobStarted {
        #[serde(serialize_with = "lossy_path")]
        input: PathBuf,
        steps: usize,
    },
    StepStarted {
        index: usize,
        task: String,
    },
    StepFinished {
        index: usize,
        task: String,
        elapsed_ms: u128,
    },
    JobFinished {
        #[serde(serialize_with = "lossy_path")]
        input: PathBuf,
        #[serde(serialize_with = "lossy_paths")]
        outputs: Vec<PathBuf>,
        elapsed_ms: u128,
    },
    JobFailed {
        #[serde(serialize_with = "lossy_path")]
        input: PathBuf,
        error: String,
    },
}

fn lossy_path<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

fn lossy_paths<S: Serializer>(paths: &[PathBuf], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(paths.iter().map(|path| path.to_string_lossy()))
}

pub struct Pipeline<'a> {
    spec: &'a PipelineSpec,
    models: &'a mut dyn ModelProvider,
    chat: &'a dyn ChatClient,
    inputs: HashSet<PathBuf>,
    claimed: HashSet<PathBuf>,
}

impl<'a> Pipeline<'a> {
    pub fn new(
        spec: &'a PipelineSpec,
        models: &'a mut dyn ModelProvider,
        chat: &'a dyn ChatClient,
    ) -> Self {
        Self {
            spec,
            models,
            chat,
            inputs: HashSet::new(),
            claimed: HashSet::new(),
        }
    }

    pub fn protect_inputs<'p>(&mut self, inputs: impl IntoIterator<Item = &'p Path>) {
        self.inputs.extend(
            inputs
                .into_iter()
                .filter_map(|input| fs::canonicalize(input).ok()),
        );
    }

    pub fn run(&mut self, input: &Path, output: &Path) -> Result<JobReport, PipelineError> {
        self.run_with(input, output, OnExists::Fail, &mut |_| {})
    }

    pub fn run_with(
        &mut self,
        input: &Path,
        output: &Path,
        on_exists: OnExists,
        emit: &mut dyn FnMut(RunEvent),
    ) -> Result<JobReport, PipelineError> {
        let started = Instant::now();
        let Self {
            spec,
            models,
            chat,
            inputs,
            claimed,
        } = self;
        inputs.insert(fs::canonicalize(input).map_err(PipelineError::io_at(input))?);
        let mut outputs = OutputSet::new(inputs, output, spec, claimed, on_exists)?;
        let mut image = load_rgba(input)?;
        emit(RunEvent::JobStarted {
            input: input.to_path_buf(),
            steps: spec.steps().len(),
        });
        for (index, step) in spec.steps().iter().enumerate() {
            emit(RunEvent::StepStarted {
                index,
                task: step.name().to_owned(),
            });
            let step_started = Instant::now();
            image = apply(step, image, &mut **models, *chat, &mut outputs)?;
            emit(RunEvent::StepFinished {
                index,
                task: step.name().to_owned(),
                elapsed_ms: step_started.elapsed().as_millis(),
            });
            tracing::info!(
                task = step.name(),
                width = image.width(),
                height = image.height(),
                elapsed_ms = step_started.elapsed().as_millis(),
                "step finished"
            );
        }
        let final_output = outputs.claim_final()?;
        save_output(&final_output, on_exists, |path| save_rgba(&image, path))?;
        Ok(JobReport {
            input: input.to_path_buf(),
            outputs: outputs.written,
            elapsed_ms: started.elapsed().as_millis(),
        })
    }
}

fn apply(
    step: &Step,
    image: RgbaImage,
    models: &mut dyn ModelProvider,
    chat: &dyn ChatClient,
    outputs: &mut OutputSet<'_>,
) -> Result<RgbaImage, PipelineError> {
    match step {
        Step::Crop(bounds) => crop(&image, *bounds),
        Step::RemoveBackground(settings) => remove_background(image, settings, models),
        Step::Trim(settings) => trim_transparent(&image, settings.margin()),
        Step::Upscale(settings) => upscale(image, settings, models),
        Step::Resize(settings) => resize(image, settings),
        Step::EstimateDepth(settings) => {
            let depth = estimate_depth(&image, settings, models)?;
            let path = outputs.claim(step)?;
            save_output(&path, outputs.on_exists, |temporary| {
                save_gray16(&depth, temporary)
            })?;
            Ok(image)
        }
        Step::Transcribe(settings) => {
            let text = transcribe(&image, settings, chat)?;
            let path = outputs.claim(step)?;
            save_output(&path, outputs.on_exists, |temporary| {
                write_text(temporary, &text)
            })?;
            Ok(image)
        }
        Step::Save(_) => {
            let path = outputs.claim(step)?;
            save_output(&path, outputs.on_exists, |temporary| {
                save_rgba(&image, temporary)
            })?;
            Ok(image)
        }
    }
}

fn save_output(
    path: &Path,
    on_exists: OnExists,
    write: impl FnOnce(&Path) -> Result<(), PipelineError>,
) -> Result<(), PipelineError> {
    let parent = path
        .parent()
        .expect("planned output has a parent directory");
    let suffix = path.extension().expect("planned output has an extension");
    let suffix = format!(".{}", suffix.to_string_lossy());
    let staging =
        staging_file(parent, &suffix, CREATED_FILE_MODE).map_err(PipelineError::io_at(parent))?;
    write(staging.path())?;
    let result = match on_exists {
        OnExists::Overwrite => staging.persist(path),
        OnExists::Fail | OnExists::Increment => staging.persist_noclobber(path),
    };
    result.map_err(|error| PipelineError::Io {
        path: path.to_path_buf(),
        source: error.error,
    })?;
    Ok(())
}

fn write_text(path: &Path, text: &str) -> Result<(), PipelineError> {
    fs::write(path, format!("{text}\n")).map_err(PipelineError::io_at(path))
}

fn resolved(path: &Path) -> Result<PathBuf, PipelineError> {
    match path.try_exists().map_err(PipelineError::io_at(path))? {
        true => fs::canonicalize(path).map_err(PipelineError::io_at(path)),
        false => Ok(path.to_path_buf()),
    }
}

struct OutputSet<'a> {
    inputs: &'a HashSet<PathBuf>,
    directory: PathBuf,
    stem: String,
    extension: String,
    final_output: PathBuf,
    claimed: &'a mut HashSet<PathBuf>,
    written: Vec<PathBuf>,
    on_exists: OnExists,
}

impl<'a> OutputSet<'a> {
    fn new(
        inputs: &'a HashSet<PathBuf>,
        output: &Path,
        spec: &PipelineSpec,
        claimed: &'a mut HashSet<PathBuf>,
        on_exists: OnExists,
    ) -> Result<Self, PipelineError> {
        let unsupported = || PipelineError::UnsupportedOutput(output.to_path_buf());
        if !matches!(
            ImageFormat::from_path(output),
            Ok(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
        ) {
            return Err(unsupported());
        }
        let (Some(stem), Some(extension)) = (output.file_stem(), output.extension()) else {
            return Err(unsupported());
        };
        let parent = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(PipelineError::io_at(parent))?;
        let directory = fs::canonicalize(parent).map_err(PipelineError::io_at(parent))?;
        let base_stem = stem.to_string_lossy();
        let mut stem = base_stem.to_string();
        let mut candidate_number = 2u64;
        let extension = extension.to_string_lossy().into_owned();
        let planned = loop {
            let final_output = directory.join(format!("{stem}.{extension}"));
            let mut paths = vec![final_output];
            paths.extend(
                spec.steps()
                    .iter()
                    .filter_map(Step::side_output)
                    .map(|output| {
                        let ext = output.extension.unwrap_or(&extension);
                        directory.join(format!("{stem}{}.{ext}", output.suffix))
                    }),
            );
            let mut unique = HashSet::with_capacity(paths.len());
            let mut collision = None;
            for path in &paths {
                if !unique.insert(path.clone()) {
                    return Err(PipelineError::DuplicateOutput(path.clone()));
                }
                let on_disk = resolved(path)?;
                if inputs.contains(&on_disk) || claimed.contains(&on_disk) || claimed.contains(path)
                {
                    collision = Some(path);
                }
            }
            let keeps_existing_files = on_exists != OnExists::Overwrite;
            let occupied = collision.or_else(|| {
                paths
                    .iter()
                    .find(|path| keeps_existing_files && path.exists())
            });
            match (on_exists, occupied) {
                (_, None) => break paths,
                (OnExists::Fail | OnExists::Overwrite, Some(path)) => {
                    return Err(PipelineError::OutputCollision((*path).clone()));
                }
                (OnExists::Increment, Some(_)) => {
                    stem = format!("{base_stem}_{candidate_number}");
                    candidate_number = candidate_number
                        .checked_add(1)
                        .ok_or_else(|| PipelineError::OutputCollision(output.to_path_buf()))?;
                }
            }
        };
        let final_output = planned[0].clone();
        claimed.extend(planned);
        Ok(Self {
            inputs,
            stem,
            extension,
            final_output,
            directory,
            claimed,
            written: Vec::new(),
            on_exists,
        })
    }

    fn claim(&mut self, step: &Step) -> Result<PathBuf, PipelineError> {
        let output = step
            .side_output()
            .expect("only steps with a side output claim a path");
        let extension = output.extension.unwrap_or(&self.extension);
        let path = self
            .directory
            .join(format!("{}{}.{extension}", self.stem, output.suffix));
        if path == self.final_output {
            return Err(PipelineError::DuplicateOutput(path));
        }
        self.register(path)
    }

    fn claim_final(&mut self) -> Result<PathBuf, PipelineError> {
        self.register(self.final_output.clone())
    }

    fn register(&mut self, path: PathBuf) -> Result<PathBuf, PipelineError> {
        let on_disk = resolved(&path)?;
        if self.written.contains(&path) || self.written.contains(&on_disk) {
            return Err(PipelineError::DuplicateOutput(path));
        }
        if self.inputs.contains(&on_disk) || !self.claimed.contains(&path) {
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
    fn manual_depth_pipeline_with_empty_save_suffix_preserves_its_input() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 28, 28);
        let original = fs::read(&input).expect("original input");
        let spec = PipelineSpec::from_json(
            r#"{"version":1,"steps":[{"task":"estimate_depth","resolution":28},{"task":"save","suffix":""}]}"#,
        )
        .expect("saved pipeline parses");
        let mut models = FakeModels::with_session(horizontal_ramp_session());
        let chat = FakeChat::replying("unused");

        let report = Pipeline::new(&spec, &mut models, &chat)
            .run_with(&input, &input, OnExists::Increment, &mut |_| {})
            .expect("manual depth run");

        assert_eq!(
            file_names(&report),
            vec!["input_2_depth.png", "input_2_snapshot.png", "input_2.png"]
        );
        assert_eq!(fs::read(&input).expect("unchanged input"), original);
        assert_eq!(
            image::open(&report.outputs[0]).expect("depth map").color(),
            image::ColorType::L16
        );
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
    fn structured_transcribe_step_writes_json_next_to_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 8, 8);
        let output = dir.path().join("result.png");
        let spec = PipelineSpec::from_json(
            r#"{"version":1,"steps":[
                {"task":"transcribe","json_schema":{"type":"object"},"output_suffix":"_text"}
            ]}"#,
        )
        .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying(r#"{"lines":["Moon Potion"]}"#);

        let report = Pipeline::new(&spec, &mut models, &chat)
            .run(&input, &output)
            .expect("pipeline succeeds");

        assert_eq!(file_names(&report), vec!["result_text.json", "result.png"]);
        let json = fs::read_to_string(&report.outputs[0]).expect("transcription");
        assert_eq!(json, concat!(r#"{"lines":["Moon Potion"]}"#, "\n"));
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
    fn refuses_to_overwrite_input_through_parent_components() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let sneaky = dir.path().join("nested").join("..").join("input.png");
        let mut models = FakeModels::default();

        let result = run(r#"{"version":1,"steps":[]}"#, &mut models, &input, &sneaky);

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
        assert!(image::open(&input).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_output_symlinked_to_input() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(&input, &link).expect("symlink");
        let mut models = FakeModels::default();

        let result = run(r#"{"version":1,"steps":[]}"#, &mut models, &input, &link);

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
    }

    #[test]
    fn side_outputs_cannot_collide_across_jobs() {
        let dir = TempDir::new().expect("temp dir");
        let first = write_input(&dir, 4, 4);
        let second = dir.path().join("other.png");
        fs::copy(&first, &second).expect("second input");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_4x"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut pipeline = Pipeline::new(&spec, &mut models, &chat);
        let out = dir.path().join("out");

        pipeline
            .run(&first, &out.join("a.png"))
            .expect("first job succeeds");
        let result = pipeline.run(&second, &out.join("a_4x.png"));

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
    }

    #[test]
    fn missing_input_creates_no_output_directory() {
        let dir = TempDir::new().expect("temp dir");
        let output = dir.path().join("never").join("result.png");
        let mut models = FakeModels::default();

        let result = run(
            r#"{"version":1,"steps":[]}"#,
            &mut models,
            &dir.path().join("missing.png"),
            &output,
        );

        assert!(matches!(result, Err(PipelineError::Io { .. })));
        assert!(!dir.path().join("never").exists());
    }

    #[test]
    fn rejects_outputs_without_supported_image_extension() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let mut models = FakeModels::default();

        for output in ["result", "result.txt", "result.gif"] {
            let result = run(
                r#"{"version":1,"steps":[]}"#,
                &mut models,
                &input,
                &dir.path().join(output),
            );

            assert!(matches!(result, Err(PipelineError::UnsupportedOutput(_))));
        }
    }

    #[test]
    fn webp_outputs_keep_transparency_for_snapshots() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 64, 64);
        let output = dir.path().join("result.webp");
        let mut models = FakeModels::with_session(square_mask_session(1024));
        let spec = r#"{"version":1,"steps":[
            {"task":"remove_background"},
            {"task":"save","suffix":"_cutout"}
        ]}"#;

        let report = run(spec, &mut models, &input, &output).expect("pipeline succeeds");

        assert_eq!(
            file_names(&report),
            vec!["result_cutout.webp", "result.webp"]
        );
        let decoded = image::open(&output).expect("webp").into_rgba8();
        assert_eq!(decoded.get_pixel(0, 0)[3], 0);
        assert_eq!(decoded.get_pixel(32, 32)[3], 255);
    }

    #[test]
    fn refuses_side_outputs_that_collide_for_png_outputs() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();
        let spec = r#"{"version":1,"steps":[
            {"task":"save","suffix":"_a"},
            {"task":"estimate_depth","output_suffix":"_a"}
        ]}"#;

        let result = run(spec, &mut models, &input, &output);

        assert!(matches!(result, Err(PipelineError::DuplicateOutput(_))));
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

    #[test]
    fn fail_policy_checks_side_outputs_before_any_step_runs() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let side = dir.path().join("result_saved.png");
        fs::write(&side, b"existing").expect("existing output");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_saved"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut events = Vec::new();

        let result = Pipeline::new(&spec, &mut models, &chat).run_with(
            &input,
            &output,
            OnExists::Fail,
            &mut |event| events.push(event),
        );

        assert!(matches!(result, Err(PipelineError::OutputCollision(path)) if path == side));
        assert!(!output.exists());
        assert_eq!(fs::read(&side).expect("unchanged"), b"existing");
        assert!(events.is_empty());
    }

    #[test]
    fn increment_policy_uses_one_stem_for_final_and_side_outputs() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        fs::write(dir.path().join("result_saved.png"), b"existing").expect("existing side");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_saved"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut events = Vec::new();

        let report = Pipeline::new(&spec, &mut models, &chat)
            .run_with(&input, &output, OnExists::Increment, &mut |event| {
                events.push(event)
            })
            .expect("incremented run");

        assert_eq!(
            file_names(&report),
            vec!["result_2_saved.png", "result_2.png"]
        );
        assert_eq!(
            fs::read(dir.path().join("result_saved.png")).expect("original side"),
            b"existing"
        );
        assert!(matches!(
            events.first(),
            Some(RunEvent::JobStarted { steps: 1, .. })
        ));
        assert!(matches!(
            events.get(1),
            Some(RunEvent::StepStarted { index: 0, .. })
        ));
        assert!(matches!(
            events.get(2),
            Some(RunEvent::StepFinished { index: 0, .. })
        ));
    }

    #[test]
    fn increment_policy_renames_outputs_when_the_input_occupies_the_requested_name() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let original = fs::read(&input).expect("original input");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_saved"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");

        let report = Pipeline::new(&spec, &mut models, &chat)
            .run_with(&input, &input, OnExists::Increment, &mut |_| {})
            .expect("incremented run");

        assert_eq!(
            file_names(&report),
            vec!["input_2_saved.png", "input_2.png"]
        );
        assert_eq!(fs::read(&input).expect("unchanged input"), original);
    }

    #[test]
    fn depth_outputs_share_the_incremented_stem_when_the_input_is_in_the_output_folder() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"estimate_depth"}]}"#)
            .expect("valid spec");
        let inputs = HashSet::from([fs::canonicalize(&input).expect("canonical input")]);
        let mut claimed = HashSet::new();

        let outputs = OutputSet::new(&inputs, &input, &spec, &mut claimed, OnExists::Increment)
            .expect("planned outputs");

        assert_eq!(outputs.final_output, dir.path().join("input_2.png"));
        assert!(
            outputs
                .claimed
                .contains(&dir.path().join("input_2_depth.png"))
        );
        assert!(!outputs.claimed.contains(&input));
    }

    #[test]
    fn overwrite_policy_still_refuses_to_replace_the_input() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let original = fs::read(&input).expect("original input");
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[]}"#).expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");

        let result = Pipeline::new(&spec, &mut models, &chat).run_with(
            &input,
            &input,
            OnExists::Overwrite,
            &mut |_| {},
        );

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
        assert_eq!(fs::read(&input).expect("unchanged input"), original);
    }

    #[test]
    fn overwrite_policy_replaces_existing_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        fs::write(&output, b"old").expect("old output");
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[]}"#).expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");

        Pipeline::new(&spec, &mut models, &chat)
            .run_with(&input, &output, OnExists::Overwrite, &mut |_| {})
            .expect("overwrite run");

        assert!(image::open(&output).is_ok());
    }

    #[test]
    fn overwrite_policy_replaces_existing_side_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let side = dir.path().join("result_saved.png");
        fs::write(&side, b"old").expect("old side output");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_saved"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");

        Pipeline::new(&spec, &mut models, &chat)
            .run_with(&input, &output, OnExists::Overwrite, &mut |_| {})
            .expect("overwrite run");

        assert!(image::open(&side).is_ok());
        assert!(image::open(&output).is_ok());
    }

    #[test]
    fn overwrite_policy_refuses_to_replace_the_input_of_a_later_job() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let later = dir.path().join("result_saved.png");
        fs::copy(&input, &later).expect("later input");
        let original = fs::read(&later).expect("later input bytes");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_saved"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut pipeline = Pipeline::new(&spec, &mut models, &chat);
        pipeline.protect_inputs([input.as_path(), later.as_path()]);

        let result = pipeline.run_with(
            &input,
            &dir.path().join("result.png"),
            OnExists::Overwrite,
            &mut |_| {},
        );

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
        assert_eq!(fs::read(&later).expect("later input survives"), original);
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_policy_refuses_another_name_for_an_earlier_output() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let first = dir.path().join("first.png");
        let alias = dir.path().join("alias.png");
        let spec = PipelineSpec::from_json(r#"{"version":1,"steps":[]}"#).expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut pipeline = Pipeline::new(&spec, &mut models, &chat);
        pipeline
            .run_with(&input, &first, OnExists::Overwrite, &mut |_| {})
            .expect("first job succeeds");
        std::os::unix::fs::symlink(&first, &alias).expect("alias");

        let result = pipeline.run_with(&input, &alias, OnExists::Overwrite, &mut |_| {});

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
    }

    #[test]
    fn overwrite_policy_refuses_outputs_of_earlier_jobs() {
        let dir = TempDir::new().expect("temp dir");
        let first = write_input(&dir, 4, 4);
        let second = dir.path().join("other.png");
        fs::copy(&first, &second).expect("second input");
        let spec =
            PipelineSpec::from_json(r#"{"version":1,"steps":[{"task":"save","suffix":"_4x"}]}"#)
                .expect("valid spec");
        let mut models = FakeModels::default();
        let chat = FakeChat::replying("unused");
        let mut pipeline = Pipeline::new(&spec, &mut models, &chat);
        let out = dir.path().join("out");
        pipeline
            .run_with(&first, &out.join("a.png"), OnExists::Overwrite, &mut |_| {})
            .expect("first job succeeds");

        let result = pipeline.run_with(
            &second,
            &out.join("a_4x.png"),
            OnExists::Overwrite,
            &mut |_| {},
        );

        assert!(matches!(result, Err(PipelineError::OutputCollision(_))));
        let snapshot = image::open(out.join("a_4x.png")).expect("first snapshot stays");
        assert_eq!((snapshot.width(), snapshot.height()), (4, 4));
    }

    #[cfg(unix)]
    #[test]
    fn outputs_get_the_permissions_of_newly_created_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let reference = dir.path().join("reference");
        fs::File::create(&reference).expect("reference file");
        let mut models = FakeModels::default();

        run(r#"{"version":1,"steps":[]}"#, &mut models, &input, &output)
            .expect("pipeline succeeds");

        let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode();
        assert_eq!(mode(&output), mode(&reference));
    }

    #[test]
    fn failed_step_leaves_no_partial_final_output_or_staging_file() {
        let dir = TempDir::new().expect("temp dir");
        let input = write_input(&dir, 4, 4);
        let output = dir.path().join("result.png");
        let mut models = FakeModels::default();

        let result = run(
            r#"{"version":1,"steps":[{"task":"crop","x":3,"y":3,"width":4,"height":4}]}"#,
            &mut models,
            &input,
            &output,
        );

        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 1);
    }

    #[test]
    fn failed_output_write_removes_staging_file() {
        let dir = TempDir::new().expect("temp dir");
        let output = dir.path().join("result.png");

        let result = save_output(&output, OnExists::Fail, |staging| {
            fs::write(staging, b"partial").expect("write partial output");
            Err(PipelineError::OutputCollision(staging.to_path_buf()))
        });

        assert!(result.is_err());
        assert!(!output.exists());
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 0);
    }

    #[test]
    fn events_serialize_with_stable_protocol_names() {
        let started = serde_json::to_value(RunEvent::JobStarted {
            input: PathBuf::from("page.png"),
            steps: 2,
        })
        .expect("serialize start");
        let failed = serde_json::to_value(RunEvent::JobFailed {
            input: PathBuf::from("page.png"),
            error: String::from("missing model"),
        })
        .expect("serialize failure");

        assert_eq!(started["event"], "job_started");
        assert_eq!(started["steps"], 2);
        assert_eq!(failed["event"], "job_failed");
        assert_eq!(failed["error"], "missing model");
    }
}
