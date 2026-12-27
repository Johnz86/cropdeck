use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::filesystem::PipelineDialogKind;
use crate::pipelines::queue::{JobId, QueueEvent};
use crate::pipelines::{PipelineId, TriggerEvent, dispatch};
use crate::shortcuts::ShortcutAction;

use super::format_bar::bar_button;
use super::icons::{PLAY, STOP};
use super::{CropDeckApp, display_file_name};

const HISTORY_LIMIT: usize = 50;
const PLAY_HIGHLIGHT_DURATION: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerIntent {
    Arm,
    RunFiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PipelinePicker {
    intent: PickerIntent,
    highlighted: usize,
}

impl PipelinePicker {
    fn new(intent: PickerIntent) -> Self {
        Self {
            intent,
            highlighted: 0,
        }
    }

    fn navigate(&mut self, count: usize, upward: bool) {
        if count == 0 {
            return;
        }
        self.highlighted = if upward {
            if self.highlighted == 0 {
                count - 1
            } else {
                self.highlighted - 1
            }
        } else if self.highlighted + 1 == count {
            0
        } else {
            self.highlighted + 1
        };
    }
}

#[derive(Debug, Default)]
pub(super) struct PipelineRuns {
    jobs: HashMap<JobId, RunEntry>,
    waiting: VecDeque<JobId>,
    running: Option<JobId>,
    history: VecDeque<JobId>,
}

#[derive(Debug)]
struct RunEntry {
    pipeline: String,
    input: Option<PathBuf>,
    started: Option<Instant>,
    step: Option<String>,
    outcome: Option<RunOutcome>,
}

#[derive(Debug)]
enum RunOutcome {
    Finished {
        outputs: Vec<PathBuf>,
        output_directory: Option<PathBuf>,
    },
    Failed {
        error: String,
        log_tail: String,
    },
    Cancelled,
}

impl PipelineRuns {
    pub(super) fn pending_count(&self) -> usize {
        self.waiting.len() + usize::from(self.running.is_some())
    }

    pub(super) fn reserve(&mut self, job: JobId, pipeline: String, input: Option<PathBuf>) {
        self.jobs.insert(
            job,
            RunEntry {
                pipeline,
                input,
                started: None,
                step: None,
                outcome: None,
            },
        );
        self.waiting.push_back(job);
    }

    fn record(&mut self, event: QueueEvent) -> Option<(bool, String)> {
        match event {
            QueueEvent::Queued {
                job,
                pipeline,
                input,
            } => {
                if !self.jobs.contains_key(&job) {
                    self.reserve(job, pipeline, input);
                }
                None
            }
            QueueEvent::Started { job } => {
                self.waiting.retain(|waiting| *waiting != job);
                self.running = Some(job);
                if let Some(entry) = self.jobs.get_mut(&job) {
                    entry.started = Some(Instant::now());
                }
                None
            }
            QueueEvent::StepStarted {
                job,
                index,
                count,
                task,
            } => {
                if let Some(entry) = self.jobs.get_mut(&job) {
                    entry.step = Some(if count == 0 {
                        task
                    } else {
                        format!("{}/{} {task}", index + 1, count)
                    });
                }
                None
            }
            QueueEvent::DownloadProgress {
                job,
                model,
                received,
                total,
            } => {
                if let Some(entry) = self.jobs.get_mut(&job) {
                    entry.step = Some(format!("Downloading {model}: {received}/{total} bytes"));
                }
                None
            }
            QueueEvent::Finished {
                job,
                outputs,
                output_directory,
                ..
            } => {
                if let Some(entry) = self.jobs.get_mut(&job) {
                    let subject = entry
                        .input
                        .as_deref()
                        .map_or("models".to_owned(), display_file_name);
                    let message = format!("Processed {subject} with {}", entry.pipeline);
                    entry.outcome = Some(RunOutcome::Finished {
                        outputs,
                        output_directory,
                    });
                    self.finish(job);
                    return Some((false, message));
                }
                None
            }
            QueueEvent::Failed {
                job,
                error,
                log_tail,
            } => {
                if let Some(entry) = self.jobs.get_mut(&job) {
                    let message = format!("Pipeline {} failed: {error}", entry.pipeline);
                    entry.outcome = Some(RunOutcome::Failed { error, log_tail });
                    self.finish(job);
                    return Some((true, message));
                }
                None
            }
            QueueEvent::Cancelled { job } => {
                if let Some(entry) = self.jobs.get_mut(&job) {
                    entry.outcome = Some(RunOutcome::Cancelled);
                    self.finish(job);
                }
                None
            }
            QueueEvent::Duplicate { job } => {
                self.waiting.retain(|waiting| *waiting != job);
                self.jobs.remove(&job);
                None
            }
        }
    }

    fn finish(&mut self, job: JobId) {
        if self.running == Some(job) {
            self.running = None;
        }
        self.waiting.retain(|waiting| *waiting != job);
        self.history.push_front(job);
        while self.history.len() > HISTORY_LIMIT {
            if let Some(oldest) = self.history.pop_back() {
                self.jobs.remove(&oldest);
            }
        }
    }
}

enum QueueAction {
    Cancel(JobId),
    Clear,
    Pause(bool),
    Reveal(PathBuf),
    OpenDirectory(PathBuf),
}

impl CropDeckApp {
    pub(super) fn quit_confirmation(&mut self, context: &egui::Context) {
        let modal =
            egui::Modal::new(egui::Id::unique("cropdeck_pipeline_quit")).show(context, |ui| {
                ui.heading("Quit while pipelines are running?");
                ui.label(format!(
                    "{} pipeline jobs are running or waiting.",
                    self.pipeline_runs.pending_count()
                ));
                ui.horizontal(|ui| {
                    let quit = ui.button("Quit").clicked();
                    let keep = ui.button("Keep running").clicked();
                    (quit, keep)
                })
                .inner
            });
        if modal.inner.0 {
            self.quit_confirmed = true;
            self.quit_confirmation_open = false;
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if modal.inner.1 || modal.should_close() {
            self.quit_confirmation_open = false;
        }
    }

    pub(super) fn dispatch_completed_export(&mut self, path: &Path) {
        self.enqueue_trigger(TriggerEvent::ExportCompleted {
            path: path.to_path_buf(),
        });
    }

    pub(super) fn quick_pipeline_shortcut(&mut self) {
        if self.quick_pipeline.is_some() {
            self.play_quick_pipeline();
        } else {
            self.open_quick_pipeline_picker(PickerIntent::Arm);
        }
    }

    pub(super) fn open_quick_pipeline_picker(&mut self, intent: PickerIntent) {
        self.pipeline_picker = Some(PipelinePicker::new(intent));
    }

    pub(super) fn arm_quick_pipeline(&mut self, pipeline: PipelineId) {
        if self
            .config
            .pipelines()
            .definitions
            .iter()
            .any(|definition| definition.id == pipeline)
        {
            self.quick_pipeline = Some(pipeline);
        }
    }

    pub(super) fn run_files_for_quick_pipeline(&mut self) {
        if let Some(pipeline) = self.quick_pipeline
            && self
                .config
                .pipelines()
                .definitions
                .iter()
                .any(|definition| definition.id == pipeline)
        {
            self.open_pipeline_picker(PipelineDialogKind::RunFiles, Some(pipeline));
        } else {
            self.quick_pipeline = None;
            self.open_quick_pipeline_picker(PickerIntent::RunFiles);
        }
    }

    fn play_quick_pipeline(&mut self) {
        let Some(pipeline) = self.quick_pipeline else {
            self.open_quick_pipeline_picker(PickerIntent::Arm);
            return;
        };
        if !self
            .config
            .pipelines()
            .definitions
            .iter()
            .any(|definition| definition.id == pipeline)
        {
            self.quick_pipeline = None;
            self.open_quick_pipeline_picker(PickerIntent::Arm);
            return;
        }
        self.pipeline_play_highlight_until = Some(Instant::now() + PLAY_HIGHLIGHT_DURATION);
        if let Some(input) = self.last_export.clone() {
            self.enqueue_trigger(TriggerEvent::Manual {
                pipeline,
                inputs: vec![input],
            });
        } else {
            self.open_pipeline_picker(PipelineDialogKind::RunFiles, Some(pipeline));
        }
    }

    pub(super) fn run_pipeline_on(&mut self, pipeline: PipelineId, inputs: Vec<PathBuf>) {
        self.enqueue_trigger(TriggerEvent::Manual { pipeline, inputs });
    }

    fn enqueue_trigger(&mut self, event: TriggerEvent) {
        let automatic = matches!(event, TriggerEvent::ExportCompleted { .. });
        let jobs = dispatch(
            &event,
            self.config.pipelines(),
            self.config.export().destination(),
        );
        let Some(queue) = self.pipeline_queue.as_ref() else {
            if !jobs.is_empty() {
                self.report_error("Pipeline queue is unavailable");
            }
            return;
        };
        let mut accepted = Vec::new();
        let mut unready = Vec::new();
        let errors: Vec<String> = jobs
            .into_iter()
            .filter_map(|job| {
                let name = job.pipeline.name.clone();
                let input = job.input.clone();
                if let Err(error) = job.pipeline.validate() {
                    return Some(if automatic {
                        format!("Skipped pipeline {name}: {error}")
                    } else {
                        format!("Could not run pipeline {name}: {error}")
                    });
                }
                if automatic
                    && let Some(error) = self.pipeline_dialog.readiness_failure(&job.pipeline)
                {
                    unready.push(job.pipeline.id);
                    return Some(format!(
                        "Skipped pipeline {name}: {error}; checking the program again"
                    ));
                }
                match queue.enqueue(job) {
                    Ok(id) => {
                        accepted.push((id, name, input));
                        None
                    }
                    Err(error) => Some(format!("Could not queue pipeline {name}: {error}")),
                }
            })
            .collect();
        for (id, name, input) in accepted {
            self.pipeline_runs.reserve(id, name, Some(input));
        }
        for pipeline in unready {
            self.pipeline_dialog.recheck_readiness(pipeline);
        }
        for error in errors {
            self.report_error(error);
        }
    }

    pub(super) fn poll_pipeline_queue(&mut self) {
        let Some(queue) = self.pipeline_queue.as_ref() else {
            return;
        };
        let mut events = Vec::new();
        loop {
            match queue.poll() {
                Ok(Some(event)) => events.push(event),
                Ok(None) => break,
                Err(error) => {
                    self.report_error(format!("Pipeline queue error: {error}"));
                    break;
                }
            }
        }
        for event in events {
            if let Some((failed, message)) = self.pipeline_runs.record(event) {
                if failed {
                    self.report_error(message);
                } else {
                    self.notify(message);
                }
            }
        }
    }

    pub(super) fn pipeline_controls(&mut self, ui: &mut egui::Ui) {
        let Some(pipeline) = self.quick_pipeline else {
            return;
        };
        let Some(name) = self
            .config
            .pipelines()
            .definitions
            .iter()
            .find(|definition| definition.id == pipeline)
            .map(|definition| definition.name.as_str())
        else {
            self.quick_pipeline = None;
            return;
        };
        let highlighted = self
            .pipeline_play_highlight_until
            .is_some_and(|until| Instant::now() < until);
        let mut play = bar_button(egui::RichText::new(PLAY).size(18.0));
        if highlighted {
            play = play.fill(ui.visuals().selection.bg_fill);
            if let Some(until) = self.pipeline_play_highlight_until {
                ui.ctx()
                    .request_repaint_after(until.saturating_duration_since(Instant::now()));
            }
        }
        let play_clicked = ui
            .add_enabled(self.pipeline_queue.is_some(), play)
            .on_hover_ui(|ui| {
                ui.label(format!(
                    "Run {name} ({})",
                    self.config.shortcuts().display(ShortcutAction::RunPipeline)
                ));
            })
            .clicked();
        if play_clicked {
            self.play_quick_pipeline();
        }
        if ui
            .add(bar_button(egui::RichText::new(STOP).size(18.0)))
            .on_hover_text("Clear quick pipeline selection; running jobs continue")
            .clicked()
        {
            self.quick_pipeline = None;
            self.pipeline_play_highlight_until = None;
        }
    }

    pub(super) fn show_pipeline_picker(&mut self, context: &egui::Context) {
        let Some(mut picker) = self.pipeline_picker.take() else {
            return;
        };
        let definitions = &self.config.pipelines().definitions;
        let count = definitions.len();
        if picker.highlighted >= count && count > 0 {
            picker.highlighted = count - 1;
        }
        let (upward, downward, enter) = context.input(|input| {
            (
                input.key_pressed(egui::Key::ArrowUp),
                input.key_pressed(egui::Key::ArrowDown),
                input.key_pressed(egui::Key::Enter),
            )
        });
        if upward {
            picker.navigate(count, true);
        } else if downward {
            picker.navigate(count, false);
        }
        let mut chosen = if enter {
            definitions
                .get(picker.highlighted)
                .map(|definition| definition.id)
        } else {
            None
        };
        let mut configure = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("cropdeck_quick_pipeline_picker")).show(
            context,
            |ui| {
                ui.set_width(360.0_f32.min((context.content_rect().width() - 32.0).max(1.0)));
                ui.heading("Choose pipeline");
                ui.separator();
                if definitions.is_empty() {
                    ui.label("No pipelines are configured.");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for (index, definition) in definitions.iter().enumerate() {
                                let response = ui.selectable_label(
                                    picker.highlighted == index,
                                    &definition.name,
                                );
                                if response.clicked() {
                                    chosen = Some(definition.id);
                                }
                                if (upward || downward) && picker.highlighted == index {
                                    response.scroll_to_me(Some(egui::Align::Center));
                                }
                            }
                        });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Configure...").clicked() {
                        configure = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            },
        );
        if let Some(pipeline) = chosen {
            self.arm_quick_pipeline(pipeline);
            if picker.intent == PickerIntent::RunFiles {
                self.run_files_for_quick_pipeline();
            }
        } else if configure {
            self.pipeline_dialog_open = true;
        } else if !cancel && !modal.should_close() {
            self.pipeline_picker = Some(picker);
        }
    }

    pub(super) fn pipeline_indicator(&mut self, ui: &mut egui::Ui) {
        let idle = self.pipeline_runs.pending_count() == 0;
        if idle && self.pipeline_runs.history.is_empty() {
            return;
        }
        let label = if idle {
            String::from("Pipeline history")
        } else if self.config.pipelines().paused {
            format!(
                "Pipeline paused, {} waiting",
                self.pipeline_runs.waiting.len()
            )
        } else if let Some(job) = self.pipeline_runs.running {
            let step = self
                .pipeline_runs
                .jobs
                .get(&job)
                .and_then(|entry| entry.step.as_deref())
                .unwrap_or("running");
            format!(
                "Pipeline {}/{} {step}",
                1,
                self.pipeline_runs.pending_count()
            )
        } else {
            format!("Pipeline {} waiting", self.pipeline_runs.waiting.len())
        };
        if self.pipeline_runs.running.is_some() {
            ui.add(egui::Spinner::new().size(12.0));
        }
        let trigger = ui.button(label);
        let mut action = None;
        egui::Popup::menu(&trigger)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(390.0);
                if let Some(job) = self.pipeline_runs.running
                    && let Some(entry) = self.pipeline_runs.jobs.get(&job)
                {
                    ui.horizontal(|ui| {
                        ui.strong(format!(
                            "{}: {}",
                            entry.pipeline,
                            entry
                                .input
                                .as_deref()
                                .map_or("Models".to_owned(), display_file_name)
                        ));
                        if ui.small_button("Cancel").clicked() {
                            action = Some(QueueAction::Cancel(job));
                        }
                    });
                    if let Some(step) = &entry.step {
                        ui.label(step);
                    }
                    if let Some(started) = entry.started {
                        ui.label(format!("{}s elapsed", started.elapsed().as_secs()));
                    }
                    ui.separator();
                }
                for job in &self.pipeline_runs.waiting {
                    if let Some(entry) = self.pipeline_runs.jobs.get(job) {
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{}: {}",
                                entry.pipeline,
                                entry
                                    .input
                                    .as_deref()
                                    .map_or("Models".to_owned(), display_file_name)
                            ));
                            if ui.small_button("Remove").clicked() {
                                action = Some(QueueAction::Cancel(*job));
                            }
                        });
                    }
                }
                ui.separator();
                if ui
                    .button(if self.config.pipelines().paused {
                        "Resume"
                    } else {
                        "Pause"
                    })
                    .clicked()
                {
                    action = Some(QueueAction::Pause(!self.config.pipelines().paused));
                }
                if ui.button("Clear queue").clicked() {
                    action = Some(QueueAction::Clear);
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for job in &self.pipeline_runs.history {
                            if let Some(entry) = self.pipeline_runs.jobs.get(job) {
                                ui.collapsing(
                                    format!(
                                        "{}: {}",
                                        entry.pipeline,
                                        entry
                                            .input
                                            .as_deref()
                                            .map_or("Models".to_owned(), display_file_name)
                                    ),
                                    |ui| match &entry.outcome {
                                        Some(RunOutcome::Finished {
                                            outputs,
                                            output_directory,
                                        }) => {
                                            ui.label("Finished");
                                            if let Some(path) = outputs.first() {
                                                if ui.button("Reveal").clicked() {
                                                    action =
                                                        Some(QueueAction::Reveal(path.clone()));
                                                }
                                            } else if let Some(path) = output_directory
                                                && ui.button("Open output folder").clicked()
                                            {
                                                action =
                                                    Some(QueueAction::OpenDirectory(path.clone()));
                                            }
                                        }
                                        Some(RunOutcome::Failed { error, log_tail }) => {
                                            ui.colored_label(ui.visuals().error_fg_color, error);
                                            if !log_tail.is_empty() {
                                                ui.collapsing("Log", |ui| {
                                                    ui.monospace(log_tail);
                                                });
                                            }
                                        }
                                        Some(RunOutcome::Cancelled) => {
                                            ui.label("Cancelled");
                                        }
                                        None => {}
                                    },
                                );
                            }
                        }
                    });
            });
        if let Some(action) = action {
            self.apply_queue_action(action);
        }
        if !idle {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    fn apply_queue_action(&mut self, action: QueueAction) {
        match action {
            QueueAction::Cancel(job) => {
                if let Some(queue) = &self.pipeline_queue
                    && let Err(error) = queue.cancel(job)
                {
                    self.report_error(error.to_string());
                }
            }
            QueueAction::Clear => {
                if let Some(queue) = &self.pipeline_queue
                    && let Err(error) = queue.cancel_all()
                {
                    self.report_error(error.to_string());
                }
            }
            QueueAction::Pause(paused) => {
                if let Some(queue) = &self.pipeline_queue
                    && let Err(error) = queue.set_paused(paused)
                {
                    self.report_error(error.to_string());
                    return;
                }
                self.config.pipelines_mut().paused = paused;
            }
            QueueAction::Reveal(path) => {
                if let Some(filesystem) = &self.filesystem
                    && let Err(error) = filesystem.reveal(path)
                {
                    self.report_error(error.to_string());
                }
            }
            QueueAction::OpenDirectory(path) => {
                if let Some(filesystem) = &self.filesystem
                    && let Err(error) = filesystem.open_directory(path)
                {
                    self.report_error(error.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_picker_wraps_through_available_definitions() {
        let mut picker = PipelinePicker::new(PickerIntent::Arm);

        picker.navigate(3, true);
        assert_eq!(picker.highlighted, 2);
        picker.navigate(3, false);
        assert_eq!(picker.highlighted, 0);
        picker.navigate(0, false);
        assert_eq!(picker.highlighted, 0);
    }
}
