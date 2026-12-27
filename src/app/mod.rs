mod capture;
mod crop_commands;
mod crop_position;
mod dialogs;
mod file_drop;
mod format_bar;
mod icons;
mod interaction;
mod output_actions;
mod panels;
mod path_field;
mod pipeline_dialog;
mod pipeline_form;
mod pipeline_runs;
mod shortcut_editor;
mod shortcuts;
mod size_rail;
mod sources;
mod workspace;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::clipboard::ClipboardService;
use crate::config::{AppConfig, ConfigError};
use crate::desktop_integration;
use crate::export::ExportQueue;
use crate::filesystem::{DialogKind, FilesystemService};
use crate::image_io::{ImageQueue, SourceImage};
use crate::loader::ImageLoader;
use crate::pipelines::queue::RunQueue;
use crate::pipelines::service::ProgramService;
use crate::presets::SizeTier;
use crate::viewport::TiledTexture;

use self::capture::CapturePlan;
use self::crop_position::CoordinateEditor;
use self::panels::RecentExistence;
use self::path_field::PathField;
use self::pipeline_dialog::PipelineDialog;
use self::pipeline_runs::{PipelinePicker, PipelineRuns};
use self::shortcut_editor::ShortcutEditor;
use self::shortcuts::InputFocus;
use self::workspace::WorkspaceState;

const MEBIBYTE: usize = 1_024 * 1_024;
const STATUS_LIFETIME: Duration = Duration::from_secs(4);
const ERROR_HOLD: Duration = Duration::from_secs(5);
const SCAN_MERGE_MINIMUM: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveScan {
    root: PathBuf,
    generation: u64,
    is_folder: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum CropSizePreference {
    #[default]
    Automatic,
    Tier(SizeTier),
    Maximum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigPersistence {
    SaveOnExit,
    KeepUnreadableFile,
}

fn startup_config(
    loaded: Result<AppConfig, ConfigError>,
    startup_errors: &mut Vec<String>,
) -> (AppConfig, ConfigPersistence) {
    match loaded {
        Ok(config) => (config, ConfigPersistence::SaveOnExit),
        Err(error) => {
            tracing::error!("settings could not be loaded and will not be saved on exit: {error}");
            startup_errors.push(format!(
                "Settings could not be loaded and will not be saved this session: {error}"
            ));
            (AppConfig::default(), ConfigPersistence::KeepUnreadableFile)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusLevel {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusMessage {
    text: String,
    level: StatusLevel,
    shown_at: Instant,
}

impl StatusMessage {
    fn new(text: impl Into<String>, level: StatusLevel) -> Self {
        Self {
            text: text.into(),
            level,
            shown_at: Instant::now(),
        }
    }

    fn yields_to_info(&self, now: Instant) -> bool {
        match self.level {
            StatusLevel::Info => true,
            StatusLevel::Error => now.duration_since(self.shown_at) >= ERROR_HOLD,
        }
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        match self.level {
            StatusLevel::Info => Some(STATUS_LIFETIME.saturating_sub(now - self.shown_at)),
            StatusLevel::Error => None,
        }
    }
}

pub struct CropDeckApp {
    config: AppConfig,
    config_persistence: ConfigPersistence,
    queue: Option<ImageQueue>,
    source: Option<SourceImage>,
    texture: Option<TiledTexture>,
    workspace: WorkspaceState,
    settings_open: bool,
    about_open: bool,
    custom_ratio_width: u32,
    custom_ratio_height: u32,
    size_preference: CropSizePreference,
    output_width: u32,
    output_height: u32,
    preserve_output_size: bool,
    filename_template: String,
    filename_template_error: Option<String>,
    export_queue: Option<ExportQueue>,
    clipboard: Option<ClipboardService>,
    loader: Option<ImageLoader>,
    awaited: Option<PathBuf>,
    pending_exports: HashSet<PathBuf>,
    next_export_index: u64,
    status: Option<StatusMessage>,
    filesystem: Option<FilesystemService>,
    scan: Option<ActiveScan>,
    pending_paths: Vec<PathBuf>,
    recent_existence: RecentExistence,
    dialog_in_flight: Option<DialogKind>,
    capture_plan: Option<CapturePlan>,
    last_export: Option<PathBuf>,
    source_field: PathField,
    destination_field: PathField,
    shortcut_editor: ShortcutEditor,
    coordinate_editor: CoordinateEditor,
    pipeline_queue: Option<RunQueue>,
    program_service: Option<ProgramService>,
    pipeline_runs: PipelineRuns,
    quick_pipeline: Option<crate::pipelines::PipelineId>,
    pipeline_picker: Option<PipelinePicker>,
    pipeline_play_highlight_until: Option<Instant>,
    pipeline_dialog_open: bool,
    pipeline_dialog: PipelineDialog,
    quit_confirmation_open: bool,
    quit_confirmed: bool,
}

impl CropDeckApp {
    #[must_use]
    pub fn new(creation_context: &eframe::CreationContext<'_>) -> Self {
        icons::install(&creation_context.egui_ctx);
        let mut startup_errors = Vec::new();
        let (config, config_persistence) =
            startup_config(AppConfig::load_or_default(), &mut startup_errors);
        let mut startup_notice = None;
        match desktop_integration::install_for_appimage() {
            Ok(true) => startup_notice = Some("CropDeck was added to the application menu"),
            Ok(false) => {}
            Err(error) => startup_errors.push(format!("Desktop integration failed: {error}")),
        }
        let ratio = config.aspect_ratio();
        let output_size = config.export().output_size();
        let export_queue = ExportQueue::new(creation_context.egui_ctx.clone())
            .map_err(|error| startup_errors.push(format!("Export worker could not start: {error}")))
            .ok();
        let clipboard = ClipboardService::new(creation_context.egui_ctx.clone())
            .map_err(|error| {
                startup_errors.push(format!("Clipboard worker could not start: {error}"));
            })
            .ok();
        let cache_budget_bytes = config.cache_budget_megabytes() as usize * MEBIBYTE;
        let loader = ImageLoader::new(2, creation_context.egui_ctx.clone(), cache_budget_bytes)
            .map_err(|error| startup_errors.push(format!("Image loader could not start: {error}")))
            .ok();
        let filesystem = FilesystemService::new(creation_context.egui_ctx.clone())
            .map_err(|error| {
                startup_errors.push(format!("Filesystem worker could not start: {error}"));
            })
            .ok();
        let pipeline_data_directory = directories::ProjectDirs::from("org", "cropdeck", "CropDeck")
            .map(|project| project.data_dir().join("pipeline"));
        let pipeline_queue = pipeline_data_directory.as_ref().and_then(|directory| {
            RunQueue::new(
                creation_context.egui_ctx.clone(),
                directory.clone(),
                config.pipelines().paused,
            )
            .map_err(|error| {
                startup_errors.push(format!("Pipeline queue could not start: {error}"))
            })
            .ok()
        });
        let program_service = pipeline_data_directory.as_ref().and_then(|directory| {
            ProgramService::new(creation_context.egui_ctx.clone(), directory.clone())
                .map_err(|error| {
                    startup_errors
                        .push(format!("Pipeline program service could not start: {error}"))
                })
                .ok()
        });
        let destination_field = PathField::from_committed(config.export().destination());
        let mut app = Self {
            custom_ratio_width: ratio.width(),
            custom_ratio_height: ratio.height(),
            size_preference: CropSizePreference::Automatic,
            output_width: output_size.map_or(1_024, |(width, _height)| width),
            output_height: output_size.map_or(1_024, |(_width, height)| height),
            preserve_output_size: output_size.is_none(),
            filename_template: config.export().filename_template().to_owned(),
            filename_template_error: None,
            export_queue,
            clipboard,
            loader,
            awaited: None,
            pending_exports: HashSet::new(),
            next_export_index: 1,
            config,
            config_persistence,
            queue: None,
            source: None,
            texture: None,
            workspace: WorkspaceState::default(),
            settings_open: false,
            about_open: false,
            status: None,
            filesystem,
            scan: None,
            pending_paths: Vec::new(),
            recent_existence: RecentExistence::default(),
            dialog_in_flight: None,
            capture_plan: None,
            last_export: None,
            source_field: PathField::default(),
            destination_field,
            shortcut_editor: ShortcutEditor::default(),
            coordinate_editor: CoordinateEditor::default(),
            pipeline_queue,
            program_service,
            pipeline_runs: PipelineRuns::default(),
            quick_pipeline: None,
            pipeline_picker: None,
            pipeline_play_highlight_until: None,
            pipeline_dialog_open: false,
            pipeline_dialog: PipelineDialog::default(),
            quit_confirmation_open: false,
            quit_confirmed: false,
        };
        if let Some(notice) = startup_notice {
            app.notify(notice);
        }
        for error in startup_errors {
            app.report_error(error);
        }
        app
    }

    fn notify(&mut self, text: impl Into<String>) {
        if self
            .status
            .as_ref()
            .is_none_or(|status| status.yields_to_info(Instant::now()))
        {
            self.status = Some(StatusMessage::new(text, StatusLevel::Info));
        }
    }

    fn report_error(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::error!("{text}");
        self.status = Some(StatusMessage::new(text, StatusLevel::Error));
    }

    fn accepts_storable_path(&mut self, path: &Path) -> bool {
        let storable = path.to_str().is_some();
        if !storable {
            self.report_error(format!(
                "{} cannot be used because its name is not valid Unicode",
                path.display()
            ));
        }
        storable
    }

    fn input_focus(&self, context: &egui::Context) -> InputFocus {
        InputFocus::current(
            context,
            self.settings_open
                || self.about_open
                || self.shortcut_editor.is_open()
                || self.pipeline_dialog_open
                || self.pipeline_picker.is_some()
                || self.quit_confirmation_open,
        )
    }
}

impl eframe::App for CropDeckApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        if context.input(|input| input.viewport().close_requested())
            && self.pipeline_runs.pending_count() > 0
            && !self.quit_confirmed
        {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_confirmation_open = true;
        }
        self.poll_filesystem();
        self.poll_loader(&context);
        self.poll_pipeline_service(&context);
        self.poll_exports();
        self.poll_pipeline_queue();
        self.poll_clipboard();
        self.toolbar(ui);
        self.status_bar(ui);
        self.workspace(ui);
        self.file_drop(&context);
        if self.settings_open {
            self.settings_dialog(&context);
        }
        if self.about_open {
            self.about_dialog(&context);
        }
        if self.shortcut_editor.is_open() {
            self.shortcut_dialog(&context);
        }
        if self.pipeline_dialog_open {
            self.pipeline_dialog(&context);
        }
        if self.pipeline_picker.is_some() {
            self.show_pipeline_picker(&context);
        }
        if self.quit_confirmation_open {
            self.quit_confirmation(&context);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        match self.config_persistence {
            ConfigPersistence::SaveOnExit => {
                if let Err(error) = self.config.save() {
                    self.report_error(format!("Settings could not be saved: {error}"));
                }
            }
            ConfigPersistence::KeepUnreadableFile => {
                tracing::warn!("settings were not saved to keep the unreadable settings file");
            }
        }
        if let Some(loader) = self.loader.take()
            && let Err(error) = loader.shutdown()
        {
            self.report_error(format!("Image loader could not stop cleanly: {error}"));
        }
        if let Some(export_queue) = self.export_queue.take()
            && let Err(error) = export_queue.shutdown()
        {
            self.report_error(format!("Export worker could not stop cleanly: {error}"));
        }
        if let Some(clipboard) = self.clipboard.take()
            && let Err(error) = clipboard.shutdown()
        {
            self.report_error(format!("Clipboard worker could not stop cleanly: {error}"));
        }
        if let Some(filesystem) = self.filesystem.take()
            && let Err(error) = filesystem.shutdown()
        {
            self.report_error(format!("Filesystem worker could not stop cleanly: {error}"));
        }
        if let Some(pipeline_queue) = self.pipeline_queue.take()
            && let Err(error) = pipeline_queue.shutdown()
        {
            self.report_error(format!("Pipeline queue could not stop cleanly: {error}"));
        }
        self.program_service.take();
    }
}

fn display_file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_display_omits_parent_directories() {
        assert_eq!(
            display_file_name(Path::new("chapters/page10.webp")),
            "page10.webp"
        );
    }

    #[test]
    fn unreadable_settings_are_never_saved_over() {
        let mut startup_errors = Vec::new();

        let (config, persistence) = startup_config(
            Err(ConfigError::ConfigDirectoryUnavailable),
            &mut startup_errors,
        );

        assert!(config.recent_sources().is_empty());
        assert_eq!(persistence, ConfigPersistence::KeepUnreadableFile);
        assert_eq!(startup_errors.len(), 1);
    }

    #[test]
    fn loaded_settings_are_saved_on_exit() {
        let mut startup_errors = Vec::new();

        let (_, persistence) = startup_config(Ok(AppConfig::default()), &mut startup_errors);

        assert_eq!(persistence, ConfigPersistence::SaveOnExit);
        assert!(startup_errors.is_empty());
    }

    #[test]
    fn informational_status_expires_and_errors_persist() {
        let info = StatusMessage::new("Loaded page.webp", StatusLevel::Info);
        let error = StatusMessage::new("Export failed", StatusLevel::Error);
        let later = info.shown_at + STATUS_LIFETIME + Duration::from_millis(1);

        assert_eq!(info.remaining(info.shown_at), Some(STATUS_LIFETIME));
        assert_eq!(info.remaining(later), Some(Duration::ZERO));
        assert_eq!(error.remaining(later), None);
    }

    #[test]
    fn a_fresh_error_is_not_replaced_by_information() {
        let info = StatusMessage::new("Loaded page.webp", StatusLevel::Info);
        let error = StatusMessage::new("Export failed", StatusLevel::Error);

        assert!(info.yields_to_info(info.shown_at));
        assert!(!error.yields_to_info(error.shown_at));
        assert!(error.yields_to_info(error.shown_at + ERROR_HOLD));
    }
}
