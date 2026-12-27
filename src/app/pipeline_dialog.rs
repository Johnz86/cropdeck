use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::filesystem::PipelineDialogKind;
use crate::pipelines::catalog::{ProgramCatalog, TaskEffect, step_summary};
use crate::pipelines::service::{ServiceRequestId, ServiceResponse};
use crate::pipelines::{PipelineDefinition, PipelineId, PipelineProgram, StepEntry, Trigger};

use super::CropDeckApp;
use super::pipeline_form::{edit_step_form, new_step};

const VALIDATION_DELAY: Duration = Duration::from_millis(300);
const MODAL_WIDTH: f32 = 920.0;

fn modal_dimensions(viewport: egui::Vec2) -> (f32, f32, bool) {
    let width = MODAL_WIDTH.min((viewport.x - 24.0).max(1.0));
    let body_height = (viewport.y - 110.0).max(40.0);
    (width, body_height, width < 820.0)
}

#[derive(Default)]
pub(super) struct PipelineDialog {
    pub selected_step: Option<usize>,
    catalog: Option<ProgramCatalog>,
    template_catalog: Option<ProgramCatalog>,
    catalog_target: Option<(PipelineId, Option<PathBuf>)>,
    description_request: Option<ServiceRequestId>,
    template_request: Option<ServiceRequestId>,
    validation_request: Option<ServiceRequestId>,
    next_request: u64,
    changed_at: Option<Instant>,
    description_status: String,
    validation_status: String,
    file_target: Option<PipelineId>,
    file_kind: Option<PipelineDialogKind>,
    export_document: Option<String>,
    readiness: HashMap<PipelineId, ProgramReadiness>,
    program_draft: ProgramDraft,
}

#[derive(Debug, Default)]
struct ProgramDraft {
    pipeline: Option<PipelineId>,
    committed_executable: PathBuf,
    executable: String,
    arguments: String,
}

impl ProgramDraft {
    fn sync(&mut self, pipeline: PipelineId, program: &PipelineProgram) {
        let (executable, arguments) = match program {
            PipelineProgram::Protocol { executable } => {
                (executable.as_deref().unwrap_or(Path::new("")), &[][..])
            }
            PipelineProgram::Command {
                executable,
                arguments,
            } => (executable.as_path(), arguments.as_slice()),
        };
        let switched = self.pipeline.replace(pipeline) != Some(pipeline);
        if switched || self.committed_executable != executable {
            self.committed_executable = executable.to_path_buf();
            self.executable = executable.display().to_string();
        }
        if switched
            || self
                .arguments
                .lines()
                .ne(arguments.iter().map(String::as_str))
        {
            self.arguments = arguments.join("\n");
        }
    }

    fn executable_edited(&self) -> bool {
        self.executable != self.committed_executable.display().to_string()
    }

    fn commit_executable(&mut self) -> PathBuf {
        self.committed_executable = PathBuf::from(&self.executable);
        self.committed_executable.clone()
    }

    fn parsed_arguments(&self) -> Vec<String> {
        self.arguments.lines().map(str::to_owned).collect()
    }
}

fn runs_protocol_executable(program: &PipelineProgram, executable: Option<&Path>) -> bool {
    match program {
        PipelineProgram::Protocol {
            executable: current,
        } => current.as_deref() == executable,
        PipelineProgram::Command { .. } => false,
    }
}

fn steps_have_tasks(steps: &[serde_json::Value]) -> bool {
    steps
        .iter()
        .all(|step| step.get("task").is_some_and(serde_json::Value::is_string))
}

struct ProgramReadiness {
    program: PipelineProgram,
    request: ServiceRequestId,
    result: Option<Result<(), String>>,
}

impl PipelineDialog {
    fn next_id(&mut self) -> ServiceRequestId {
        self.next_request = self.next_request.wrapping_add(1);
        ServiceRequestId(self.next_request)
    }

    fn invalidate(&mut self) {
        self.changed_at = Some(Instant::now());
        self.validation_status = String::from("Checking...");
        self.validation_request = None;
    }

    fn accept(&mut self, response: ServiceResponse) {
        match response {
            ServiceResponse::Described { id, result } if self.description_request == Some(id) => {
                self.description_request = None;
                match result {
                    Ok(catalog) => {
                        self.description_status = format!(
                            "{} {}, protocol {}",
                            catalog.program.name, catalog.program.version, catalog.protocol
                        );
                        self.catalog = Some(catalog);
                        self.invalidate();
                    }
                    Err(error) => {
                        self.description_status = error.to_string();
                        self.catalog = None;
                        self.validation_status.clear();
                    }
                }
            }
            ServiceResponse::Validated { id, result } if self.validation_request == Some(id) => {
                self.validation_request = None;
                self.validation_status = match result {
                    Ok(()) => String::from("Valid"),
                    Err(error) => error.to_string(),
                };
            }
            ServiceResponse::Described { id, result } if self.template_request == Some(id) => {
                self.template_request = None;
                match result {
                    Ok(catalog) => self.template_catalog = Some(catalog),
                    Err(error) => self.description_status = error.to_string(),
                }
            }
            ServiceResponse::Described { .. }
            | ServiceResponse::Validated { .. }
            | ServiceResponse::Checked { .. } => {}
        }
    }

    fn retarget_catalog(&mut self, target: Option<(PipelineId, Option<PathBuf>)>) -> bool {
        if target == self.catalog_target {
            return false;
        }
        self.catalog_target = target;
        self.catalog = None;
        self.description_request = None;
        self.validation_request = None;
        self.selected_step = None;
        self.description_status.clear();
        self.validation_status.clear();
        true
    }

    pub(super) fn readiness_failure(&self, definition: &PipelineDefinition) -> Option<&str> {
        self.readiness
            .get(&definition.id)
            .filter(|state| state.program == definition.program)
            .and_then(|state| state.result.as_ref()?.as_ref().err())
            .map(String::as_str)
    }

    pub(super) fn recheck_readiness(&mut self, pipeline: PipelineId) {
        self.readiness.remove(&pipeline);
    }

    pub(super) fn readiness_error(&self, definition: &PipelineDefinition) -> Option<String> {
        let Some(state) = self.readiness.get(&definition.id) else {
            return Some(String::from("program is being checked"));
        };
        if state.program != definition.program {
            return Some(String::from("program is being checked"));
        }
        match &state.result {
            Some(Ok(())) => None,
            Some(Err(error)) => Some(error.clone()),
            None => Some(String::from("program is being checked")),
        }
    }
}

enum DialogAction {
    SelectClose,
    New,
    Duplicate(PipelineId),
    Delete(PipelineId),
    Template(String, Vec<serde_json::Value>),
    Select(PipelineId),
    MovePipeline(usize, usize),
    Fetch(PipelineId),
    Run(PipelineId),
    BrowseExecutable(PipelineId),
    BrowseOutput(PipelineId),
    Import,
    Export(PipelineId),
}

#[derive(Clone)]
struct PipelineDrag(usize);

#[derive(Clone)]
struct StepDrag(usize);

fn drop_destination(source: usize, row: usize, lower_half: bool, count: usize) -> Option<usize> {
    if source >= count || row >= count {
        return None;
    }
    let insertion = row + usize::from(lower_half);
    let destination = insertion.saturating_sub(usize::from(source < insertion));
    (destination != source).then_some(destination)
}

fn drop_on_lower_half(response: &egui::Response, pointer: Option<egui::Pos2>) -> bool {
    pointer.is_some_and(|pointer| pointer.y >= response.rect.center().y)
}

fn paint_drop_indicator(ui: &egui::Ui, response: &egui::Response, lower_half: bool) {
    let y = if lower_half {
        response.rect.bottom()
    } else {
        response.rect.top()
    };
    ui.painter().line_segment(
        [
            egui::pos2(response.rect.left(), y),
            egui::pos2(response.rect.right(), y),
        ],
        egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProgramKind {
    Bundled,
    Protocol,
    Command,
}

impl CropDeckApp {
    pub(super) fn open_pipeline_picker(
        &mut self,
        kind: PipelineDialogKind,
        target: Option<PipelineId>,
    ) {
        if self.pipeline_dialog.file_kind.is_some() {
            return;
        }
        let Some(filesystem) = self.filesystem.as_ref() else {
            self.report_error("Filesystem worker is unavailable");
            return;
        };
        match filesystem.open_pipeline_dialog(kind) {
            Ok(()) => {
                self.pipeline_dialog.file_kind = Some(kind);
                self.pipeline_dialog.file_target = target;
            }
            Err(error) => self.report_error(format!("Could not open file picker: {error}")),
        }
    }

    pub(super) fn apply_pipeline_dialog_result(
        &mut self,
        kind: PipelineDialogKind,
        paths: Vec<PathBuf>,
    ) {
        if self.pipeline_dialog.file_kind != Some(kind) {
            return;
        }
        self.pipeline_dialog.file_kind = None;
        let target = self.pipeline_dialog.file_target.take();
        match kind {
            PipelineDialogKind::RunFiles => {
                if let Some(target) = target
                    && !paths.is_empty()
                {
                    self.run_pipeline_on(target, paths);
                }
            }
            PipelineDialogKind::Executable | PipelineDialogKind::OutputDirectory => {
                if let Some(target) = target
                    && let Some(path) = paths.into_iter().next()
                    && self.accepts_storable_path(&path)
                    && let Some(definition) = self
                        .config
                        .pipelines_mut()
                        .definitions
                        .iter_mut()
                        .find(|definition| definition.id == target)
                {
                    match kind {
                        PipelineDialogKind::Executable => match &mut definition.program {
                            PipelineProgram::Protocol { executable } => *executable = Some(path),
                            PipelineProgram::Command { executable, .. } => *executable = path,
                        },
                        PipelineDialogKind::OutputDirectory => {
                            definition.output_directory = Some(path)
                        }
                        PipelineDialogKind::RunFiles
                        | PipelineDialogKind::Import
                        | PipelineDialogKind::Export => unreachable!("handled by outer match"),
                    }
                    self.pipeline_dialog.invalidate();
                }
            }
            PipelineDialogKind::Import => {
                if let Some(path) = paths.into_iter().next()
                    && let Some(filesystem) = self.filesystem.as_ref()
                    && let Err(error) = filesystem.read_pipeline_document(path)
                {
                    self.report_error(format!("Could not import pipeline: {error}"));
                }
            }
            PipelineDialogKind::Export => {
                if let Some(path) = paths.into_iter().next()
                    && let Some(document) = self.pipeline_dialog.export_document.take()
                    && let Some(filesystem) = self.filesystem.as_ref()
                    && let Err(error) = filesystem.write_pipeline_document(path, document)
                {
                    self.report_error(format!("Could not export pipeline: {error}"));
                }
            }
        }
    }

    pub(super) fn apply_pipeline_document_read(
        &mut self,
        path: PathBuf,
        result: Result<String, std::io::Error>,
    ) {
        let text = match result {
            Ok(text) => text,
            Err(error) => {
                self.report_error(format!("Could not read pipeline document: {error}"));
                return;
            }
        };
        let document: serde_json::Value = match serde_json::from_str(&text) {
            Ok(document) => document,
            Err(error) => {
                self.report_error(format!("Could not parse pipeline document: {error}"));
                return;
            }
        };
        if document["version"]
            .as_u64()
            .is_none_or(|version| version == 0 || version > u64::from(u32::MAX))
            || !document["steps"].is_array()
        {
            self.report_error("Pipeline document needs a version and steps array");
            return;
        }
        let name = path
            .file_stem()
            .map_or(String::from("Imported pipeline"), |stem| {
                stem.to_string_lossy().into_owned()
            });
        let steps = document["steps"].as_array().expect("checked array").clone();
        if !steps_have_tasks(&steps) {
            self.report_error("Every pipeline step needs a task string");
            return;
        }
        let version = document["version"].as_u64().expect("checked version") as u32;
        if let Some(imported) = self.add_pipeline(name, steps)
            && let Some(definition) = self
                .config
                .pipelines_mut()
                .definitions
                .iter_mut()
                .find(|definition| definition.id == imported)
        {
            definition.document_version = version;
        }
        self.notify(format!("Imported {}", path.display()));
    }

    pub(super) fn apply_pipeline_document_written(
        &mut self,
        path: PathBuf,
        result: Result<(), std::io::Error>,
    ) {
        match result {
            Ok(()) => self.notify(format!("Exported pipeline document to {}", path.display())),
            Err(error) => self.report_error(format!("Could not export pipeline document: {error}")),
        }
    }

    pub(super) fn poll_pipeline_service(&mut self, context: &egui::Context) {
        self.request_pipeline_readiness();
        let Some(service) = self.program_service.as_ref() else {
            return;
        };
        loop {
            match service.poll() {
                Ok(Some(response)) => {
                    if let ServiceResponse::Described { id, result } = &response
                        && self.pipeline_dialog.description_request == Some(*id)
                        && let Some((target, executable)) =
                            self.pipeline_dialog.catalog_target.as_ref()
                    {
                        let executable = executable.as_deref();
                        if let Some(readiness) = self.pipeline_dialog.readiness.get_mut(target)
                            && runs_protocol_executable(&readiness.program, executable)
                        {
                            readiness.result =
                                Some(result.as_ref().map(|_| ()).map_err(ToString::to_string));
                        }
                        if let Ok(catalog) = result
                            && let Some(definition) = self
                                .config
                                .pipelines_mut()
                                .definitions
                                .iter_mut()
                                .find(|definition| {
                                    definition.id == *target
                                        && runs_protocol_executable(&definition.program, executable)
                                })
                        {
                            definition.document_version = catalog.document_version;
                        }
                    }
                    match response {
                        ServiceResponse::Checked { id, result } => {
                            let version = result.as_ref().ok().copied().flatten();
                            if let Some((pipeline, readiness)) = self
                                .pipeline_dialog
                                .readiness
                                .iter_mut()
                                .find(|(_, readiness)| readiness.request == id)
                            {
                                readiness.result =
                                    Some(result.map(|_| ()).map_err(|error| error.to_string()));
                                if let Some(version) = version
                                    && let Some(definition) = self
                                        .config
                                        .pipelines_mut()
                                        .definitions
                                        .iter_mut()
                                        .find(|definition| definition.id == *pipeline)
                                {
                                    definition.document_version = version;
                                }
                            }
                        }
                        response => self.pipeline_dialog.accept(response),
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    self.pipeline_dialog.description_status = error.to_string();
                    break;
                }
            }
        }
        if !self.pipeline_dialog_open {
            return;
        }
        let Some(changed_at) = self.pipeline_dialog.changed_at else {
            return;
        };
        let elapsed = changed_at.elapsed();
        if elapsed < VALIDATION_DELAY {
            context.request_repaint_after(VALIDATION_DELAY - elapsed);
            return;
        }
        let Some(catalog) = self.pipeline_dialog.catalog.as_ref() else {
            return;
        };
        let Some(selected) = self.config.pipelines().selected else {
            return;
        };
        let Some(definition) = self
            .config
            .pipelines()
            .definitions
            .iter()
            .find(|definition| definition.id == selected)
        else {
            return;
        };
        if let Err(error) = definition.validate() {
            self.pipeline_dialog.changed_at = None;
            self.pipeline_dialog.validation_status = error.to_string();
            return;
        }
        let PipelineProgram::Protocol { executable } = &definition.program else {
            return;
        };
        let document = match definition.render_document(catalog.document_version) {
            Ok(document) => document,
            Err(error) => {
                self.pipeline_dialog.validation_status = error.to_string();
                return;
            }
        };
        let id = self.pipeline_dialog.next_id();
        self.pipeline_dialog.changed_at = None;
        self.pipeline_dialog.validation_request = Some(id);
        if let Err(error) = service.validate(id, executable.clone(), document) {
            self.pipeline_dialog.validation_status = error.to_string();
        }
    }

    fn request_pipeline_readiness(&mut self) {
        let Some(service) = self.program_service.as_ref() else {
            return;
        };
        let definitions = &self.config.pipelines().definitions;
        let selected = self.config.pipelines().selected;
        let modal_open = self.pipeline_dialog_open;
        self.pipeline_dialog.readiness.retain(|id, _| {
            definitions.iter().any(|definition| {
                definition.id == *id
                    && (definition.triggers.contains(&Trigger::AfterExport)
                        || (modal_open && selected == Some(*id)))
            })
        });
        for definition in definitions.iter().filter(|definition| {
            definition.triggers.contains(&Trigger::AfterExport)
                || (modal_open && selected == Some(definition.id))
        }) {
            if self
                .pipeline_dialog
                .readiness
                .get(&definition.id)
                .is_some_and(|readiness| readiness.program == definition.program)
            {
                continue;
            }
            let request = self.pipeline_dialog.next_id();
            let result = service
                .check(request, definition.program.clone())
                .err()
                .map(|error| Err(error.to_string()));
            self.pipeline_dialog.readiness.insert(
                definition.id,
                ProgramReadiness {
                    program: definition.program.clone(),
                    request,
                    result,
                },
            );
        }
    }

    pub(super) fn pipeline_dialog(&mut self, context: &egui::Context) {
        self.request_bundled_templates();
        self.request_catalog_for_selection();
        let modal = egui::Modal::new(egui::Id::unique("cropdeck_pipelines")).show(context, |ui| {
            let (width, body_height, stacked) = modal_dimensions(context.content_rect().size());
            ui.set_width(width);
            ui.heading("Pipelines");
            ui.separator();
            let mut action = None;
            egui::ScrollArea::vertical()
                .max_height(body_height)
                .show(ui, |ui| {
                    if stacked {
                        self.pipeline_list(ui, body_height.min(170.0), &mut action);
                        ui.separator();
                        self.pipeline_details(ui, &mut action);
                    } else {
                        ui.horizontal_top(|ui| {
                            ui.vertical(|ui| {
                                ui.set_width(220.0);
                                self.pipeline_list(
                                    ui,
                                    (body_height - 180.0).max(80.0),
                                    &mut action,
                                );
                            });
                            ui.separator();
                            ui.vertical(|ui| {
                                ui.set_min_width(550.0_f32.min(ui.available_width()));
                                self.pipeline_details(ui, &mut action);
                            });
                        });
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.weak("Esc closes");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        action = Some(DialogAction::SelectClose);
                    }
                });
            });
            if let Some(action) = action {
                self.apply_pipeline_action(action);
            }
        });
        if modal.should_close() {
            self.pipeline_dialog_open = false;
        }
        if !self.pipeline_dialog_open {
            self.pipeline_dialog.catalog_target = None;
            self.pipeline_dialog.template_catalog = None;
            self.pipeline_dialog.template_request = None;
        }
    }

    fn request_bundled_templates(&mut self) {
        if self.config.pipelines().selected.is_some()
            || self.pipeline_dialog.template_catalog.is_some()
            || self.pipeline_dialog.template_request.is_some()
        {
            return;
        }
        let id = self.pipeline_dialog.next_id();
        self.pipeline_dialog.template_request = Some(id);
        self.pipeline_dialog.description_status = String::from("Loading templates...");
        if let Some(service) = &self.program_service {
            if let Err(error) = service.describe(id, None) {
                self.pipeline_dialog.description_status = error.to_string();
                self.pipeline_dialog.template_request = None;
            }
        } else {
            self.pipeline_dialog.description_status =
                String::from("Program service is unavailable");
            self.pipeline_dialog.template_request = None;
        }
    }

    fn request_catalog_for_selection(&mut self) {
        let target = self.config.pipelines().selected.and_then(|id| {
            self.config
                .pipelines()
                .definitions
                .iter()
                .find(|definition| definition.id == id)
                .and_then(|definition| match &definition.program {
                    PipelineProgram::Protocol { executable } => Some((id, executable.clone())),
                    PipelineProgram::Command { .. } => None,
                })
        });
        if !self.pipeline_dialog.retarget_catalog(target) {
            return;
        }
        let Some((_, executable)) = self.pipeline_dialog.catalog_target.as_ref() else {
            return;
        };
        let Some(service) = &self.program_service else {
            self.pipeline_dialog.description_status =
                String::from("Program service is unavailable");
            return;
        };
        let executable = executable.clone();
        let id = self.pipeline_dialog.next_id();
        match service.describe(id, executable) {
            Ok(()) => {
                self.pipeline_dialog.description_request = Some(id);
                self.pipeline_dialog.description_status = String::from("Loading tasks...");
            }
            Err(error) => self.pipeline_dialog.description_status = error.to_string(),
        }
    }

    fn pipeline_list(
        &mut self,
        ui: &mut egui::Ui,
        list_height: f32,
        action: &mut Option<DialogAction>,
    ) {
        let selected = self.config.pipelines().selected;
        egui::ScrollArea::vertical()
            .max_height(list_height)
            .show(ui, |ui| {
                for (index, definition) in self.config.pipelines().definitions.iter().enumerate() {
                    let (zone, dropped) =
                        ui.dnd_drop_zone::<PipelineDrag, _>(egui::Frame::NONE, |ui| {
                            ui.horizontal(|ui| {
                                ui.dnd_drag_source(
                                    egui::Id::unique(("pipeline", definition.id)),
                                    PipelineDrag(index),
                                    |ui| {
                                        ui.label("::");
                                    },
                                );
                                if ui
                                    .selectable_label(
                                        selected == Some(definition.id),
                                        &definition.name,
                                    )
                                    .clicked()
                                {
                                    *action = Some(DialogAction::Select(definition.id));
                                }
                                if let Err(error) = definition.validate() {
                                    ui.colored_label(ui.visuals().warn_fg_color, "!")
                                        .on_hover_text(error.to_string());
                                } else if definition.triggers.contains(&Trigger::AfterExport)
                                    && let Some(error) =
                                        self.pipeline_dialog.readiness_error(definition)
                                {
                                    ui.colored_label(ui.visuals().warn_fg_color, "!")
                                        .on_hover_text(error);
                                } else if selected == Some(definition.id)
                                    && matches!(
                                        definition.program,
                                        PipelineProgram::Protocol { .. }
                                    )
                                    && self.pipeline_dialog.description_request.is_none()
                                    && self.pipeline_dialog.catalog.is_none()
                                {
                                    ui.colored_label(ui.visuals().warn_fg_color, "!")
                                        .on_hover_text(&self.pipeline_dialog.description_status);
                                }
                                if selected == Some(definition.id) {
                                    if ui.small_button("Up").clicked() && index > 0 {
                                        *action =
                                            Some(DialogAction::MovePipeline(index, index - 1));
                                    }
                                    if ui.small_button("Down").clicked()
                                        && index + 1 < self.config.pipelines().definitions.len()
                                    {
                                        *action =
                                            Some(DialogAction::MovePipeline(index, index + 1));
                                    }
                                }
                            });
                        });
                    let pointer = ui.ctx().pointer_hover_pos();
                    let lower_half = drop_on_lower_half(&zone.response, pointer);
                    if zone.response.dnd_hover_payload::<PipelineDrag>().is_some() {
                        paint_drop_indicator(ui, &zone.response, lower_half);
                    }
                    if let Some(source) = dropped
                        && let Some(destination) = drop_destination(
                            source.0,
                            index,
                            lower_half,
                            self.config.pipelines().definitions.len(),
                        )
                    {
                        *action = Some(DialogAction::MovePipeline(source.0, destination));
                    }
                }
            });
        ui.separator();
        if ui.button("New").clicked() {
            *action = Some(DialogAction::New);
        }
        if selected.is_none()
            && self.pipeline_dialog.template_catalog.is_none()
            && !self.pipeline_dialog.description_status.is_empty()
        {
            ui.weak(&self.pipeline_dialog.description_status);
        }
        if let Some(catalog) = self
            .pipeline_dialog
            .catalog
            .as_ref()
            .or(self.pipeline_dialog.template_catalog.as_ref())
        {
            ui.menu_button("From template", |ui| {
                for template in &catalog.templates {
                    if ui.button(&template.name).clicked() {
                        *action = Some(DialogAction::Template(
                            template.name.clone(),
                            template.steps.clone(),
                        ));
                    }
                }
            });
        }
        if let Some(id) = selected {
            if ui.button("Duplicate").clicked() {
                *action = Some(DialogAction::Duplicate(id));
            }
            if ui.button("Delete").clicked() {
                *action = Some(DialogAction::Delete(id));
            }
            if ui.button("Export document...").clicked() {
                *action = Some(DialogAction::Export(id));
            }
        }
        if ui.button("Import document...").clicked() {
            *action = Some(DialogAction::Import);
        }
    }

    fn pipeline_details(&mut self, ui: &mut egui::Ui, action: &mut Option<DialogAction>) {
        let Some(id) = self.config.pipelines().selected else {
            ui.label("Create a pipeline to get started.");
            return;
        };
        let Some(index) = self
            .config
            .pipelines()
            .definitions
            .iter()
            .position(|definition| definition.id == id)
        else {
            return;
        };
        let mut definition = self.config.pipelines().definitions[index].clone();
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut definition.name);
            });
            self.program_editor(ui, &mut definition, action);
            ui.horizontal(|ui| {
                let mut after_export = definition.triggers.contains(&Trigger::AfterExport);
                if ui
                    .checkbox(&mut after_export, "After each export")
                    .changed()
                {
                    definition
                        .triggers
                        .retain(|trigger| *trigger != Trigger::AfterExport);
                    if after_export {
                        definition.triggers.push(Trigger::AfterExport);
                    }
                }
                ui.weak("Manual runs are always available");
            });
            if after_export_warning(&definition, self.config.export().format()) {
                ui.weak("The pipeline receives the lossy export. PNG preserves quality.");
            }
            ui.horizontal(|ui| {
                ui.label("Output directory");
                let inherited_destination = self.config.export().destination();
                let mut output = definition
                    .output_directory
                    .as_ref()
                    .map_or(String::new(), |path| path.display().to_string());
                let hint = inherited_destination.map_or_else(
                    || String::from("Next to export in a pipeline folder"),
                    |path| format!("Crop destination: {}", path.display()),
                );
                if ui
                    .add(egui::TextEdit::singleline(&mut output).hint_text(hint))
                    .changed()
                {
                    definition.output_directory =
                        (!output.is_empty()).then(|| PathBuf::from(output));
                }
                if ui.button("Browse").clicked() {
                    *action = Some(DialogAction::BrowseOutput(id));
                }
                if definition.output_directory.is_some() && ui.small_button("Use default").clicked()
                {
                    definition.output_directory = None;
                }
            });
            if definition.output_directory.is_none() && self.config.export().destination().is_some()
            {
                ui.weak("Using Settings > Destination until a pipeline folder is chosen");
            }
            ui.separator();
            if let PipelineProgram::Protocol { .. } = &definition.program {
                self.step_editor(ui, &mut definition);
                ui.separator();
                ui.label(&self.pipeline_dialog.description_status);
                ui.label(&self.pipeline_dialog.validation_status);
            } else {
                ui.weak("Command programs can overwrite their own outputs.");
                match definition.validate() {
                    Ok(()) => {
                        if let Some(error) = self.pipeline_dialog.readiness_error(&definition) {
                            ui.colored_label(ui.visuals().warn_fg_color, error);
                        } else {
                            ui.label("Valid command settings");
                        }
                    }
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if matches!(definition.program, PipelineProgram::Protocol { .. })
                    && ui.button("Download models").clicked()
                {
                    *action = Some(DialogAction::Fetch(id));
                }
                let run_label = if self.last_export.is_some() {
                    "Run on last export"
                } else {
                    "Run on files..."
                };
                if ui.button(run_label).clicked() {
                    *action = Some(DialogAction::Run(id));
                }
            });
        });
        if definition != self.config.pipelines().definitions[index] {
            self.config.pipelines_mut().definitions[index] = definition;
            if matches!(
                self.config.pipelines().definitions[index].program,
                PipelineProgram::Protocol { .. }
            ) {
                self.pipeline_dialog.invalidate();
            }
        }
    }

    fn program_editor(
        &mut self,
        ui: &mut egui::Ui,
        definition: &mut PipelineDefinition,
        action: &mut Option<DialogAction>,
    ) {
        let mut kind = match &definition.program {
            PipelineProgram::Protocol { executable: None } => ProgramKind::Bundled,
            PipelineProgram::Protocol {
                executable: Some(_),
            } => ProgramKind::Protocol,
            PipelineProgram::Command { .. } => ProgramKind::Command,
        };
        ui.horizontal(|ui| {
            ui.label("Program");
            egui::ComboBox::from_id_salt("pipeline_program_kind")
                .selected_text(match kind {
                    ProgramKind::Bundled => "CropDeck pipeline",
                    ProgramKind::Protocol => "Other protocol program",
                    ProgramKind::Command => "Command",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut kind, ProgramKind::Bundled, "CropDeck pipeline");
                    ui.selectable_value(&mut kind, ProgramKind::Protocol, "Other protocol program");
                    ui.selectable_value(&mut kind, ProgramKind::Command, "Command");
                });
        });
        let current_kind = match &definition.program {
            PipelineProgram::Protocol { executable: None } => ProgramKind::Bundled,
            PipelineProgram::Protocol {
                executable: Some(_),
            } => ProgramKind::Protocol,
            PipelineProgram::Command { .. } => ProgramKind::Command,
        };
        if kind != current_kind {
            definition.program = match kind {
                ProgramKind::Bundled => PipelineProgram::Protocol { executable: None },
                ProgramKind::Protocol => PipelineProgram::Protocol {
                    executable: Some(PathBuf::new()),
                },
                ProgramKind::Command => PipelineProgram::Command {
                    executable: PathBuf::new(),
                    arguments: Vec::new(),
                },
            };
        }
        let draft = &mut self.pipeline_dialog.program_draft;
        draft.sync(definition.id, &definition.program);
        match &mut definition.program {
            PipelineProgram::Protocol {
                executable: Some(path),
            } => {
                if executable_field(ui, draft, path) {
                    *action = Some(DialogAction::BrowseExecutable(definition.id));
                }
            }
            PipelineProgram::Command {
                executable,
                arguments,
            } => {
                if executable_field(ui, draft, executable) {
                    *action = Some(DialogAction::BrowseExecutable(definition.id));
                }
                ui.label("One argument per line. Tokens: {input}, {input_stem}, {output_dir}");
                if ui
                    .add(egui::TextEdit::multiline(&mut draft.arguments).desired_rows(3))
                    .changed()
                {
                    *arguments = draft.parsed_arguments();
                }
            }
            PipelineProgram::Protocol { executable: None } => {}
        }
    }

    fn step_editor(&mut self, ui: &mut egui::Ui, definition: &mut PipelineDefinition) {
        let catalog = self.pipeline_dialog.catalog.as_ref();
        ui.horizontal(|ui| {
            ui.strong("Steps");
            if let Some(catalog) = catalog {
                ui.menu_button("Add step", |ui| {
                    for effect in [
                        TaskEffect::ReplaceImage,
                        TaskEffect::SideOutput,
                        TaskEffect::Snapshot,
                    ] {
                        ui.label(match effect {
                            TaskEffect::ReplaceImage => "Image",
                            TaskEffect::SideOutput => "Side output",
                            TaskEffect::Snapshot => "Snapshot",
                        });
                        for task in catalog.tasks.iter().filter(|task| task.effect == effect) {
                            if ui
                                .button(&task.label)
                                .on_hover_text(&task.summary)
                                .clicked()
                            {
                                let index = self
                                    .pipeline_dialog
                                    .selected_step
                                    .map_or(definition.steps.len(), |selected| selected + 1);
                                definition.steps.insert(
                                    index,
                                    StepEntry {
                                        enabled: true,
                                        step: new_step(task),
                                    },
                                );
                                self.pipeline_dialog.selected_step = Some(index);
                                ui.close();
                            }
                        }
                    }
                });
            }
        });
        let mut move_step = None;
        let mut remove_step = None;
        let step_count = definition.steps.len();
        for (index, entry) in definition.steps.iter_mut().enumerate() {
            let (zone, dropped) = ui.dnd_drop_zone::<StepDrag, _>(egui::Frame::NONE, |ui| {
                ui.horizontal(|ui| {
                    ui.dnd_drag_source(
                        egui::Id::unique(("step", definition.id, index)),
                        StepDrag(index),
                        |ui| {
                            ui.label("::");
                        },
                    );
                    ui.checkbox(&mut entry.enabled, "");
                    let task_name = entry.step["task"].as_str().unwrap_or("Unknown");
                    let label = catalog
                        .and_then(|catalog| catalog.task(task_name))
                        .map_or(task_name, |task| task.label.as_str());
                    if ui
                        .selectable_label(
                            self.pipeline_dialog.selected_step == Some(index),
                            format!("{}. {label}", index + 1),
                        )
                        .clicked()
                    {
                        self.pipeline_dialog.selected_step = Some(index);
                    }
                    if let Some(task) = catalog.and_then(|catalog| catalog.task(task_name)) {
                        let summary = step_summary(task, &entry.step);
                        if !summary.is_empty() {
                            ui.weak(summary);
                        }
                    } else {
                        ui.colored_label(ui.visuals().warn_fg_color, "Unknown task");
                    }
                    if ui.small_button("Up").clicked() && index > 0 {
                        move_step = Some((index, index - 1));
                    }
                    if ui.small_button("Down").clicked() && index + 1 < step_count {
                        move_step = Some((index, index + 1));
                    }
                    if ui.small_button("x").clicked() {
                        remove_step = Some(index);
                    }
                });
            });
            let pointer = ui.ctx().pointer_hover_pos();
            let lower_half = drop_on_lower_half(&zone.response, pointer);
            if zone.response.dnd_hover_payload::<StepDrag>().is_some() {
                paint_drop_indicator(ui, &zone.response, lower_half);
            }
            if let Some(source) = dropped
                && let Some(destination) = drop_destination(source.0, index, lower_half, step_count)
            {
                move_step = Some((source.0, destination));
            }
        }
        if let Some(index) = remove_step {
            definition.steps.remove(index);
            self.pipeline_dialog.selected_step = None;
        } else if let Some((from, to)) = move_step
            && from < definition.steps.len()
            && to < definition.steps.len()
        {
            let entry = definition.steps.remove(from);
            definition.steps.insert(to, entry);
            self.pipeline_dialog.selected_step = Some(to);
        }
        if let Some(index) = self.pipeline_dialog.selected_step
            && let Some(entry) = definition.steps.get_mut(index)
        {
            ui.separator();
            let task_name = entry.step["task"].as_str().unwrap_or("");
            if let Some(task) = catalog.and_then(|catalog| catalog.task(task_name)) {
                ui.strong(&task.label);
                edit_step_form(ui, task, &mut entry.step);
            } else {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Unknown task. Its settings are preserved.",
                );
                ui.monospace(entry.step.to_string());
            }
        }
    }

    fn apply_pipeline_action(&mut self, action: DialogAction) {
        match action {
            DialogAction::New => {
                self.add_pipeline(String::from("New pipeline"), Vec::new());
            }
            DialogAction::Template(name, steps) => {
                if steps_have_tasks(&steps) {
                    self.add_pipeline(name, steps);
                } else {
                    self.report_error(format!("Template {name} has a step without a task"));
                }
            }
            DialogAction::Duplicate(id) => {
                if let Some(existing) = self
                    .config
                    .pipelines()
                    .definitions
                    .iter()
                    .find(|definition| definition.id == id)
                    .cloned()
                {
                    let name = format!("Copy of {}", existing.name);
                    match PipelineDefinition::new(name) {
                        Ok(mut copy) => {
                            copy.program = existing.program;
                            copy.triggers = existing.triggers;
                            copy.output_directory = existing.output_directory;
                            copy.document_version = existing.document_version;
                            copy.steps = existing.steps;
                            let id = copy.id;
                            self.config.pipelines_mut().definitions.push(copy);
                            self.config.pipelines_mut().selected = Some(id);
                        }
                        Err(error) => self.report_error(error.to_string()),
                    }
                }
            }
            DialogAction::Delete(id) => {
                let settings = self.config.pipelines_mut();
                settings
                    .definitions
                    .retain(|definition| definition.id != id);
                settings.selected = settings.definitions.first().map(|definition| definition.id);
            }
            DialogAction::Select(id) => self.config.pipelines_mut().selected = Some(id),
            DialogAction::MovePipeline(from, to) => {
                let definitions = &mut self.config.pipelines_mut().definitions;
                if from < definitions.len() && to < definitions.len() {
                    let definition = definitions.remove(from);
                    definitions.insert(to, definition);
                }
            }
            DialogAction::Fetch(id) => {
                if let Some(definition) = self
                    .config
                    .pipelines()
                    .definitions
                    .iter()
                    .find(|definition| definition.id == id)
                    .cloned()
                    && let Some(queue) = &self.pipeline_queue
                {
                    let name = definition.name.clone();
                    match queue.fetch(definition) {
                        Ok(job) => self.pipeline_runs.reserve(job, name, None),
                        Err(error) => self.report_error(error.to_string()),
                    }
                }
            }
            DialogAction::Run(id) => {
                if let Some(input) = self.last_export.clone() {
                    self.run_pipeline_on(id, vec![input]);
                } else {
                    self.open_pipeline_picker(PipelineDialogKind::RunFiles, Some(id));
                }
            }
            DialogAction::BrowseExecutable(id) => {
                self.open_pipeline_picker(PipelineDialogKind::Executable, Some(id));
            }
            DialogAction::BrowseOutput(id) => {
                self.open_pipeline_picker(PipelineDialogKind::OutputDirectory, Some(id));
            }
            DialogAction::Import => self.open_pipeline_picker(PipelineDialogKind::Import, None),
            DialogAction::Export(id) => {
                if let Some(definition) = self
                    .config
                    .pipelines()
                    .definitions
                    .iter()
                    .find(|definition| definition.id == id)
                {
                    let version = self
                        .pipeline_dialog
                        .catalog
                        .as_ref()
                        .map_or(definition.document_version, |catalog| {
                            catalog.document_version
                        });
                    match definition.render_document(version) {
                        Ok(_) if self.pipeline_dialog.file_kind.is_some() => {}
                        Ok(document) => {
                            self.pipeline_dialog.export_document = Some(document);
                            self.open_pipeline_picker(PipelineDialogKind::Export, Some(id));
                        }
                        Err(error) => self.report_error(error.to_string()),
                    }
                }
            }
            DialogAction::SelectClose => self.pipeline_dialog_open = false,
        }
    }

    fn add_pipeline(&mut self, name: String, steps: Vec<serde_json::Value>) -> Option<PipelineId> {
        match PipelineDefinition::new(name) {
            Ok(mut definition) => {
                if let Some(catalog) = self
                    .pipeline_dialog
                    .catalog
                    .as_ref()
                    .or(self.pipeline_dialog.template_catalog.as_ref())
                {
                    definition.document_version = catalog.document_version;
                }
                definition.steps = steps
                    .into_iter()
                    .map(|step| StepEntry {
                        enabled: true,
                        step,
                    })
                    .collect();
                let id = definition.id;
                self.config.pipelines_mut().definitions.push(definition);
                self.config.pipelines_mut().selected = Some(id);
                self.pipeline_dialog.selected_step = None;
                Some(id)
            }
            Err(error) => {
                self.report_error(error.to_string());
                None
            }
        }
    }
}

fn executable_field(ui: &mut egui::Ui, draft: &mut ProgramDraft, executable: &mut PathBuf) -> bool {
    ui.horizontal(|ui| {
        ui.label("Executable");
        if ui.text_edit_singleline(&mut draft.executable).lost_focus() && draft.executable_edited()
        {
            *executable = draft.commit_executable();
        }
        ui.button("Browse").clicked()
    })
    .inner
}

fn after_export_warning(
    definition: &PipelineDefinition,
    format: crate::config::ExportFormat,
) -> bool {
    definition.triggers.contains(&Trigger::AfterExport)
        && format != crate::config::ExportFormat::Png
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_body_fits_a_short_viewport_and_stacks_on_narrow_screens() {
        let (width, body_height, stacked) = modal_dimensions(egui::vec2(640.0, 420.0));

        assert_eq!(width, 616.0);
        assert_eq!(body_height, 310.0);
        assert!(stacked);
        assert!(body_height + 110.0 <= 420.0);
        assert!(!modal_dimensions(egui::vec2(1200.0, 800.0)).2);
    }

    #[test]
    fn drag_destinations_match_button_reordering() {
        let mut by_drag = vec!["first", "second", "third"];
        let destination = drop_destination(0, 2, true, by_drag.len()).expect("move down");
        let entry = by_drag.remove(0);
        by_drag.insert(destination, entry);

        let mut by_buttons = vec!["first", "second", "third"];
        let entry = by_buttons.remove(0);
        by_buttons.insert(1, entry);
        let entry = by_buttons.remove(1);
        by_buttons.insert(2, entry);

        assert_eq!(by_drag, by_buttons);
        assert_eq!(by_drag, ["second", "third", "first"]);
        assert_eq!(drop_destination(2, 0, false, 3), Some(0));
        assert_eq!(drop_destination(1, 1, false, 3), None);
        assert_eq!(drop_destination(1, 1, true, 3), None);
    }

    #[test]
    fn automatic_program_readiness_reports_pending_and_failures() {
        let definition = PipelineDefinition::new(String::from("Test")).expect("definition");
        let mut dialog = PipelineDialog::default();
        assert_eq!(
            dialog.readiness_error(&definition).as_deref(),
            Some("program is being checked")
        );
        assert_eq!(dialog.readiness_failure(&definition), None);
        dialog.readiness.insert(
            definition.id,
            ProgramReadiness {
                program: definition.program.clone(),
                request: ServiceRequestId(1),
                result: Some(Err(String::from("not found"))),
            },
        );

        assert_eq!(
            dialog.readiness_error(&definition).as_deref(),
            Some("not found")
        );
        assert_eq!(dialog.readiness_failure(&definition), Some("not found"));

        dialog.recheck_readiness(definition.id);
        assert_eq!(dialog.readiness_failure(&definition), None);
    }

    fn command(executable: &str, arguments: &[&str]) -> PipelineProgram {
        PipelineProgram::Command {
            executable: PathBuf::from(executable),
            arguments: arguments
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect(),
        }
    }

    #[test]
    fn argument_draft_keeps_a_trailing_newline_for_the_next_argument() {
        let pipeline = PipelineDefinition::new(String::from("Test"))
            .expect("definition")
            .id;
        let mut draft = ProgramDraft::default();
        draft.sync(pipeline, &command("tool", &["{input}"]));
        draft.arguments.push('\n');
        let program = PipelineProgram::Command {
            executable: PathBuf::from("tool"),
            arguments: draft.parsed_arguments(),
        };

        draft.sync(pipeline, &program);
        draft.arguments.push_str("--flag");

        assert_eq!(draft.parsed_arguments(), ["{input}", "--flag"]);
    }

    #[test]
    fn program_draft_resets_when_the_pipeline_or_committed_program_changes() {
        let first = PipelineDefinition::new(String::from("First"))
            .expect("definition")
            .id;
        let second = PipelineDefinition::new(String::from("Second"))
            .expect("definition")
            .id;
        let mut draft = ProgramDraft::default();
        draft.sync(first, &command("tool", &["a"]));
        draft.arguments.push('\n');
        draft.executable.push_str("-typing");

        draft.sync(first, &command("tool", &["a"]));
        assert_eq!(draft.executable, "tool-typing");
        assert_eq!(draft.arguments, "a\n");

        draft.sync(second, &command("tool", &["a"]));
        assert_eq!(draft.executable, "tool");
        assert_eq!(draft.arguments, "a");

        draft.sync(second, &command("/usr/bin/other", &["b", "c"]));
        assert_eq!(draft.executable, "/usr/bin/other");
        assert_eq!(draft.arguments, "b\nc");
    }

    #[test]
    fn executable_draft_is_applied_only_when_committed() {
        let pipeline = PipelineDefinition::new(String::from("Test"))
            .expect("definition")
            .id;
        let mut draft = ProgramDraft::default();
        draft.sync(pipeline, &command("tool", &[]));
        draft.executable = String::from("/opt/tool");

        let committed = draft.commit_executable();
        draft.sync(pipeline, &command("/opt/tool", &[]));

        assert_eq!(committed, PathBuf::from("/opt/tool"));
        assert_eq!(draft.executable, "/opt/tool");
    }

    #[test]
    fn unedited_executable_is_not_committed_again() {
        let pipeline = PipelineDefinition::new(String::from("Test"))
            .expect("definition")
            .id;
        let mut draft = ProgramDraft::default();
        draft.sync(pipeline, &command("/opt/tool", &[]));

        let untouched = draft.executable_edited();
        draft.executable.push_str("-v2");
        let edited = draft.executable_edited();

        assert!(!untouched);
        assert!(edited);
    }

    #[test]
    fn stale_description_is_dropped_after_the_target_changes() {
        let pipeline = PipelineDefinition::new(String::from("Test"))
            .expect("definition")
            .id;
        let mut dialog = PipelineDialog {
            catalog_target: Some((pipeline, Some(PathBuf::from("/old")))),
            description_request: Some(ServiceRequestId(3)),
            ..PipelineDialog::default()
        };
        let catalog: ProgramCatalog = serde_json::from_value(serde_json::json!({
            "protocol": 1,
            "program": {"name": "old", "version": "1"},
            "document_version": 1,
            "tasks": [],
        }))
        .expect("catalog");

        assert!(dialog.retarget_catalog(Some((pipeline, Some(PathBuf::from("/new"))))));
        dialog.accept(ServiceResponse::Described {
            id: ServiceRequestId(3),
            result: Ok(catalog),
        });

        assert!(dialog.catalog.is_none());
        assert!(dialog.description_request.is_none());
        assert!(!dialog.retarget_catalog(Some((pipeline, Some(PathBuf::from("/new"))))));
    }

    #[test]
    fn description_results_apply_only_to_the_described_executable() {
        let described = Some(Path::new("/opt/tool"));

        assert!(runs_protocol_executable(
            &PipelineProgram::Protocol {
                executable: Some(PathBuf::from("/opt/tool")),
            },
            described
        ));
        assert!(!runs_protocol_executable(
            &PipelineProgram::Protocol {
                executable: Some(PathBuf::from("/opt/other")),
            },
            described
        ));
        assert!(!runs_protocol_executable(
            &command("/opt/tool", &[]),
            described
        ));
    }

    #[test]
    fn template_steps_need_objects_with_task_names() {
        let valid = [serde_json::json!({"task": "resize"})];
        let missing_task = [serde_json::json!({"task": "resize"}), serde_json::json!({})];
        let not_object = [serde_json::json!("resize")];
        let numeric_task = [serde_json::json!({"task": 3})];

        assert!(steps_have_tasks(&valid));
        assert!(steps_have_tasks(&[]));
        assert!(!steps_have_tasks(&missing_task));
        assert!(!steps_have_tasks(&not_object));
        assert!(!steps_have_tasks(&numeric_task));
    }

    #[test]
    fn empty_pipeline_list_can_receive_bundled_templates() {
        let mut dialog = PipelineDialog {
            template_request: Some(ServiceRequestId(7)),
            ..PipelineDialog::default()
        };
        let catalog: ProgramCatalog = serde_json::from_value(serde_json::json!({
            "protocol": 1,
            "program": {"name": "bundled", "version": "1"},
            "document_version": 1,
            "tasks": [],
            "templates": [{"name": "Example", "steps": []}]
        }))
        .expect("catalog");

        dialog.accept(ServiceResponse::Described {
            id: ServiceRequestId(7),
            result: Ok(catalog),
        });

        assert!(dialog.template_request.is_none());
        assert_eq!(
            dialog
                .template_catalog
                .as_ref()
                .expect("template catalog")
                .templates[0]
                .name,
            "Example"
        );
    }
}
