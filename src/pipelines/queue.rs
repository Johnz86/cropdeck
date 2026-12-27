use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TryRecvError, select};
use eframe::egui;
use serde_json::Value;
use thiserror::Error;

use super::process::{PIPE_DRAIN_GRACE, kill_process_tree, pipeline_command};
use super::service::resolve_program;
use super::{JobRequest, PipelineDefinition, PipelineProgram, substitute_arguments};

const LOG_TAIL_BYTES: usize = 64 * 1024;

trait ProcessLauncher: Send + Sync {
    fn spawn(&self, command: &mut Command) -> io::Result<Child>;
}

struct SystemLauncher;

impl ProcessLauncher for SystemLauncher {
    fn spawn(&self, command: &mut Command) -> io::Result<Child> {
        command.spawn()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueEvent {
    Queued {
        job: JobId,
        pipeline: String,
        input: Option<PathBuf>,
    },
    Started {
        job: JobId,
    },
    StepStarted {
        job: JobId,
        index: usize,
        count: usize,
        task: String,
    },
    DownloadProgress {
        job: JobId,
        model: String,
        received: u64,
        total: u64,
    },
    Finished {
        job: JobId,
        outputs: Vec<PathBuf>,
        output_directory: Option<PathBuf>,
        elapsed: Duration,
    },
    Failed {
        job: JobId,
        error: String,
        log_tail: String,
    },
    Cancelled {
        job: JobId,
    },
    Duplicate {
        job: JobId,
    },
}

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("failed to start pipeline run queue: {0}")]
    Start(#[source] std::io::Error),
    #[error("pipeline run queue has stopped")]
    Stopped,
    #[error("pipeline job identifiers are exhausted")]
    IdExhausted,
    #[error("pipeline run queue worker panicked")]
    WorkerPanicked,
}

pub struct RunQueue {
    commands: Option<Sender<QueueCommand>>,
    events: Receiver<QueueEvent>,
    worker: Option<JoinHandle<()>>,
    next_id: AtomicU64,
    document_cache: Mutex<HashMap<super::PipelineId, (u64, Weak<str>)>>,
}

#[derive(Debug)]
enum QueueCommand {
    Enqueue(Box<Job>),
    Cancel(JobId),
    CancelAll,
    SetPaused(bool),
    Shutdown,
}

#[derive(Debug)]
enum JobKind {
    Run(JobRequest),
    Fetch(PipelineDefinition),
}

impl JobKind {
    fn definition(&self) -> &PipelineDefinition {
        match self {
            JobKind::Run(request) => &request.pipeline,
            JobKind::Fetch(definition) => definition,
        }
    }
}

fn fingerprint(definition: &PipelineDefinition) -> u64 {
    let mut hasher = DefaultHasher::new();
    definition.hash(&mut hasher);
    hasher.finish()
}

#[derive(Debug)]
struct Job {
    id: JobId,
    kind: JobKind,
    fingerprint: u64,
    document: Arc<str>,
}

struct WorkerState {
    pending: VecDeque<Box<Job>>,
    waiting: HashSet<(PathBuf, u64)>,
    paused: bool,
}

struct WorkerChannels<'a> {
    commands: &'a Receiver<QueueCommand>,
    events: &'a Sender<QueueEvent>,
    repaint: &'a egui::Context,
}

impl Job {
    fn key(&self) -> (PathBuf, u64) {
        let path = match &self.kind {
            JobKind::Run(request) => request.input.clone(),
            JobKind::Fetch(_) => PathBuf::new(),
        };
        (path, self.fingerprint)
    }

    fn definition(&self) -> &PipelineDefinition {
        self.kind.definition()
    }

    fn input(&self) -> Option<&Path> {
        match &self.kind {
            JobKind::Run(request) => Some(&request.input),
            JobKind::Fetch(_) => None,
        }
    }
}

impl RunQueue {
    pub fn new(
        repaint: egui::Context,
        data_directory: PathBuf,
        paused: bool,
    ) -> Result<Self, QueueError> {
        Self::with_launcher(repaint, data_directory, paused, Box::new(SystemLauncher))
    }

    fn with_launcher(
        repaint: egui::Context,
        data_directory: PathBuf,
        paused: bool,
        launcher: Box<dyn ProcessLauncher>,
    ) -> Result<Self, QueueError> {
        let (sender, commands) = crossbeam_channel::unbounded();
        let (events_sender, events) = crossbeam_channel::unbounded();
        let worker = thread::Builder::new()
            .name(String::from("cropdeck-pipeline-queue"))
            .spawn(move || {
                queue_worker(
                    commands,
                    events_sender,
                    repaint,
                    data_directory,
                    paused,
                    launcher.as_ref(),
                );
            })
            .map_err(QueueError::Start)?;
        Ok(Self {
            commands: Some(sender),
            events,
            worker: Some(worker),
            next_id: AtomicU64::new(1),
            document_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn enqueue(&self, request: JobRequest) -> Result<JobId, QueueError> {
        self.submit(JobKind::Run(request))
    }

    pub fn fetch(&self, definition: PipelineDefinition) -> Result<JobId, QueueError> {
        self.submit(JobKind::Fetch(definition))
    }

    fn submit(&self, kind: JobKind) -> Result<JobId, QueueError> {
        let id = self
            .next_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(1)
            })
            .map(JobId)
            .map_err(|_| QueueError::IdExhausted)?;
        let definition = kind.definition();
        let fingerprint = fingerprint(definition);
        let document = if matches!(definition.program, PipelineProgram::Protocol { .. }) {
            let mut cache = self
                .document_cache
                .lock()
                .expect("pipeline document cache mutex is not poisoned");
            if let Some((cached_fingerprint, cached_document)) = cache.get(&definition.id)
                && *cached_fingerprint == fingerprint
                && let Some(document) = cached_document.upgrade()
            {
                document
            } else {
                let document: Arc<str> = Arc::from(
                    definition
                        .render_document(definition.document_version)
                        .expect("pipeline JSON values serialize"),
                );
                cache.insert(definition.id, (fingerprint, Arc::downgrade(&document)));
                document
            }
        } else {
            Arc::from("")
        };
        self.send(QueueCommand::Enqueue(Box::new(Job {
            id,
            kind,
            fingerprint,
            document,
        })))?;
        Ok(id)
    }

    pub fn cancel(&self, job: JobId) -> Result<(), QueueError> {
        self.send(QueueCommand::Cancel(job))
    }
    pub fn cancel_all(&self) -> Result<(), QueueError> {
        self.send(QueueCommand::CancelAll)
    }
    pub fn set_paused(&self, paused: bool) -> Result<(), QueueError> {
        self.send(QueueCommand::SetPaused(paused))
    }

    fn send(&self, command: QueueCommand) -> Result<(), QueueError> {
        self.commands
            .as_ref()
            .ok_or(QueueError::Stopped)?
            .send(command)
            .map_err(|_| QueueError::Stopped)
    }

    pub fn poll(&self) -> Result<Option<QueueEvent>, QueueError> {
        match self.events.try_recv() {
            Ok(event) => Ok(Some(event)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(QueueError::Stopped),
        }
    }

    pub fn shutdown(mut self) -> Result<(), QueueError> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> Result<(), QueueError> {
        if let Some(sender) = self.commands.take() {
            let _ = sender.send(QueueCommand::Shutdown);
        }
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| QueueError::WorkerPanicked)?;
        }
        Ok(())
    }
}

impl Drop for RunQueue {
    fn drop(&mut self) {
        let _ = self.stop_and_join();
    }
}

fn emit(events: &Sender<QueueEvent>, repaint: &egui::Context, event: QueueEvent) {
    if events.send(event).is_ok() {
        repaint.request_repaint();
    }
}

fn queue_worker(
    commands: Receiver<QueueCommand>,
    events: Sender<QueueEvent>,
    repaint: egui::Context,
    data_directory: PathBuf,
    paused: bool,
    launcher: &dyn ProcessLauncher,
) {
    let mut state = WorkerState {
        pending: VecDeque::new(),
        waiting: HashSet::new(),
        paused,
    };
    let channels = WorkerChannels {
        commands: &commands,
        events: &events,
        repaint: &repaint,
    };
    loop {
        if state.paused || state.pending.is_empty() {
            let Ok(command) = commands.recv() else { break };
            if apply_idle_command(command, &mut state, &channels) {
                break;
            }
            continue;
        }
        let job = state
            .pending
            .pop_front()
            .expect("pending queue is nonempty");
        state.waiting.remove(&job.key());
        if execute_job(&job, &channels, &mut state, &data_directory, launcher) {
            break;
        }
    }
}

fn apply_idle_command(
    command: QueueCommand,
    state: &mut WorkerState,
    channels: &WorkerChannels<'_>,
) -> bool {
    match command {
        QueueCommand::Enqueue(job) => {
            if state.waiting.insert(job.key()) {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Queued {
                        job: job.id,
                        pipeline: job.definition().name.clone(),
                        input: job.input().map(Path::to_path_buf),
                    },
                );
                state.pending.push_back(job);
            } else {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Duplicate { job: job.id },
                );
            }
        }
        QueueCommand::Cancel(id) => {
            if let Some(index) = state.pending.iter().position(|job| job.id == id)
                && let Some(job) = state.pending.remove(index)
            {
                state.waiting.remove(&job.key());
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Cancelled { job: id },
                );
            }
        }
        QueueCommand::CancelAll => {
            for job in state.pending.drain(..) {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Cancelled { job: job.id },
                );
            }
            state.waiting.clear();
        }
        QueueCommand::SetPaused(value) => state.paused = value,
        QueueCommand::Shutdown => return true,
    }
    false
}

fn execute_job(
    job: &Job,
    channels: &WorkerChannels<'_>,
    state: &mut WorkerState,
    data_directory: &Path,
    launcher: &dyn ProcessLauncher,
) -> bool {
    let started = Instant::now();
    let prepared = prepare_command(job, data_directory);
    let (mut command, output_directory) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            emit(
                channels.events,
                channels.repaint,
                QueueEvent::Failed {
                    job: job.id,
                    error,
                    log_tail: String::new(),
                },
            );
            return false;
        }
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match launcher.spawn(&mut command) {
        Ok(child) => child,
        Err(error) => {
            emit(
                channels.events,
                channels.repaint,
                QueueEvent::Failed {
                    job: job.id,
                    error: format!("Could not start pipeline: {error}"),
                    log_tail: String::new(),
                },
            );
            return false;
        }
    };
    emit(
        channels.events,
        channels.repaint,
        QueueEvent::Started { job: job.id },
    );
    let result = monitor_child(job, &mut child, channels, state);
    let shutdown = matches!(result, MonitorResult::Shutdown);
    match result {
        MonitorResult::Cancelled | MonitorResult::Shutdown => emit(
            channels.events,
            channels.repaint,
            QueueEvent::Cancelled { job: job.id },
        ),
        MonitorResult::Completed {
            status,
            outputs,
            error,
            log_tail,
        } => {
            if let Some(error) = error {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Failed {
                        job: job.id,
                        error,
                        log_tail,
                    },
                );
            } else if status.success() {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Finished {
                        job: job.id,
                        outputs,
                        output_directory,
                        elapsed: started.elapsed(),
                    },
                );
            } else {
                emit(
                    channels.events,
                    channels.repaint,
                    QueueEvent::Failed {
                        job: job.id,
                        error: format!("Pipeline exited with {status}"),
                        log_tail,
                    },
                );
            }
        }
        MonitorResult::WaitFailed(error) => emit(
            channels.events,
            channels.repaint,
            QueueEvent::Failed {
                job: job.id,
                error: format!("Could not wait for pipeline: {error}"),
                log_tail: String::new(),
            },
        ),
    }
    shutdown
}

fn prepare_command(job: &Job, data_directory: &Path) -> Result<(Command, Option<PathBuf>), String> {
    fs::create_dir_all(data_directory)
        .map_err(|error| format!("Could not create pipeline data directory: {error}"))?;
    let definition = job.definition();
    let mut command = match &definition.program {
        PipelineProgram::Protocol { executable } => {
            pipeline_command(resolve_program(executable.as_deref()))
        }
        PipelineProgram::Command { executable, .. } => pipeline_command(executable),
    };
    command.current_dir(data_directory);
    let mut command_output_directory = None;
    match &job.kind {
        JobKind::Fetch(_) => {
            command.args(["fetch", "--pipeline", "-"]);
        }
        JobKind::Run(request) => {
            let input = dunce::canonicalize(&request.input)
                .map_err(|error| format!("Could not open pipeline input: {error}"))?;
            let output_directory = definition
                .output_directory_for(&input)
                .map_err(|error| error.to_string())?;
            fs::create_dir_all(&output_directory)
                .map_err(|error| format!("Could not create pipeline output directory: {error}"))?;
            let output_directory = dunce::canonicalize(output_directory)
                .map_err(|error| format!("Could not resolve pipeline output directory: {error}"))?;
            match &definition.program {
                PipelineProgram::Protocol { .. } => {
                    let stem = input
                        .file_stem()
                        .ok_or_else(|| String::from("Pipeline input has no file stem"))?;
                    let output = output_directory.join(format!("{}.png", stem.to_string_lossy()));
                    command
                        .args(["run", "--pipeline", "-"])
                        .arg("--output")
                        .arg(output)
                        .args(["--on-exists", "increment"])
                        .arg(input);
                }
                PipelineProgram::Command { arguments, .. } => {
                    let values = substitute_arguments(arguments, &input, &output_directory)
                        .map_err(|error| error.to_string())?;
                    command.args(values);
                    command_output_directory = Some(output_directory);
                }
            }
        }
    }
    Ok((command, command_output_directory))
}

enum PipeEvent {
    Line(String),
    Eof,
}

#[derive(Default)]
struct PipeState {
    outputs: Vec<PathBuf>,
    error: Option<String>,
    step_count: usize,
    log_tail: VecDeque<u8>,
}

enum MonitorResult {
    Completed {
        status: ExitStatus,
        outputs: Vec<PathBuf>,
        error: Option<String>,
        log_tail: String,
    },
    Cancelled,
    Shutdown,
    WaitFailed(std::io::Error),
}

fn monitor_child(
    job: &Job,
    child: &mut Child,
    channels: &WorkerChannels<'_>,
    state: &mut WorkerState,
) -> MonitorResult {
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");
    let mut stdin = child.stdin.take().expect("stdin was piped");
    let document = Arc::clone(&job.document);
    let (writer_sender, writer_receiver) = crossbeam_channel::bounded(1);
    thread::spawn(move || {
        let _ = writer_sender.send(stdin.write_all(document.as_bytes()));
    });
    let (line_sender, line_receiver) = crossbeam_channel::unbounded();
    thread::spawn(move || forward_lines(BufReader::new(stdout), &line_sender));
    let (error_sender, error_receiver) = crossbeam_channel::bounded(1);
    thread::spawn(move || {
        let _ = error_sender.send(read_tail(stderr));
    });
    let tick = crossbeam_channel::tick(Duration::from_millis(100));
    let mut pipe_state = PipeState::default();
    let mut cancelled = false;
    let mut shutdown = false;
    let mut commands_open = true;
    let mut stdout_done = false;
    let mut stderr_tail = None;
    let mut writer_done = false;
    let mut write_error = None;
    let mut exit: Option<(ExitStatus, Instant)> = None;
    let closed_commands = crossbeam_channel::never();
    let closed_lines = crossbeam_channel::never();
    let closed_errors = crossbeam_channel::never();
    let closed_writer = crossbeam_channel::never();
    let status = loop {
        if let Some((status, reaped_at)) = exit {
            let drained = stdout_done && stderr_tail.is_some() && writer_done;
            let abandoned = cancelled || shutdown || reaped_at.elapsed() >= PIPE_DRAIN_GRACE;
            if drained || abandoned {
                break status;
            }
        }
        let command_events = if commands_open {
            channels.commands
        } else {
            &closed_commands
        };
        let line_events = if stdout_done {
            &closed_lines
        } else {
            &line_receiver
        };
        let error_events = if stderr_tail.is_some() {
            &closed_errors
        } else {
            &error_receiver
        };
        let writer_events = if writer_done {
            &closed_writer
        } else {
            &writer_receiver
        };
        select! {
            recv(command_events) -> message => match message {
                Ok(QueueCommand::Cancel(id)) if id == job.id => {
                    cancelled = true;
                    kill_process_tree(child);
                }
                Ok(QueueCommand::CancelAll) => {
                    for waiting_job in state.pending.drain(..) {
                        emit(channels.events, channels.repaint, QueueEvent::Cancelled { job: waiting_job.id });
                    }
                    state.waiting.clear();
                    cancelled = true;
                    kill_process_tree(child);
                }
                Ok(QueueCommand::Shutdown) | Err(_) => {
                    shutdown = true;
                    commands_open = false;
                    kill_process_tree(child);
                }
                Ok(command) => {
                    apply_idle_command(command, state, channels);
                }
            },
            recv(line_events) -> message => match message {
                Ok(PipeEvent::Line(line)) => parse_event(job.id, &line, &mut pipe_state, channels.events, channels.repaint),
                Ok(PipeEvent::Eof) | Err(_) => stdout_done = true,
            },
            recv(error_events) -> message => stderr_tail = Some(message.unwrap_or_default()),
            recv(writer_events) -> message => {
                writer_done = true;
                if let Ok(Err(error)) = message {
                    write_error = Some(format!("Could not send pipeline document: {error}"));
                    kill_process_tree(child);
                }
            },
            recv(tick) -> _ => if exit.is_none() {
                match child.try_wait() {
                    Ok(Some(status)) => exit = Some((status, Instant::now())),
                    Ok(None) => {},
                    Err(error) => {
                        kill_process_tree(child);
                        let _ = child.wait();
                        return MonitorResult::WaitFailed(error);
                    }
                }
            },
        }
    };
    if shutdown {
        return MonitorResult::Shutdown;
    }
    if cancelled {
        return MonitorResult::Cancelled;
    }
    append_tail(&mut pipe_state.log_tail, &stderr_tail.unwrap_or_default());
    MonitorResult::Completed {
        status,
        outputs: pipe_state.outputs,
        error: write_error.or(pipe_state.error),
        log_tail: String::from_utf8_lossy(pipe_state.log_tail.make_contiguous()).into_owned(),
    }
}

fn forward_lines(mut reader: impl BufRead, sender: &Sender<PipeEvent>) {
    let mut buffer = Vec::new();
    while matches!(reader.read_until(b'\n', &mut buffer), Ok(read) if read > 0) {
        let line = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let event = PipeEvent::Line(String::from_utf8_lossy(line).into_owned());
        if sender.send(event).is_err() {
            return;
        }
        buffer.clear();
    }
    let _ = sender.send(PipeEvent::Eof);
}

fn parse_event(
    job: JobId,
    line: &str,
    state: &mut PipeState,
    events: &Sender<QueueEvent>,
    repaint: &egui::Context,
) {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        append_tail(&mut state.log_tail, line.as_bytes());
        append_tail(&mut state.log_tail, b"\n");
        return;
    };
    match value["event"].as_str() {
        Some("job_started") => {
            if let Some(steps) = value["steps"].as_u64() {
                state.step_count = usize::try_from(steps).unwrap_or(usize::MAX);
            }
        }
        Some("step_started") => {
            if let (Some(index), Some(task)) = (value["index"].as_u64(), value["task"].as_str()) {
                emit(
                    events,
                    repaint,
                    QueueEvent::StepStarted {
                        job,
                        index: index as usize,
                        count: state.step_count,
                        task: task.to_owned(),
                    },
                );
            }
        }
        Some("download_progress") => {
            if let (Some(model), Some(received), Some(total)) = (
                value["model"].as_str(),
                value["received"].as_u64(),
                value["total"].as_u64(),
            ) {
                emit(
                    events,
                    repaint,
                    QueueEvent::DownloadProgress {
                        job,
                        model: model.to_owned(),
                        received,
                        total,
                    },
                );
            }
        }
        Some("job_finished") => {
            if let Some(paths) = value["outputs"].as_array() {
                state.outputs.extend(
                    paths
                        .iter()
                        .filter_map(|path| path.as_str().map(PathBuf::from)),
                );
            }
        }
        Some("job_failed") => {
            state.error = value["error"].as_str().map(str::to_owned);
        }
        Some("step_finished")
        | Some("download_started")
        | Some("download_finished")
        | None
        | Some(_) => {}
    }
}

fn read_tail(mut reader: impl Read) -> Vec<u8> {
    let mut tail = VecDeque::with_capacity(LOG_TAIL_BYTES);
    let mut buffer = [0u8; 8192];
    while let Ok(read) = reader.read(&mut buffer) {
        if read == 0 {
            break;
        }
        append_tail(&mut tail, &buffer[..read]);
    }
    tail.into_iter().collect()
}

fn append_tail(tail: &mut VecDeque<u8>, bytes: &[u8]) {
    if bytes.len() >= LOG_TAIL_BYTES {
        tail.clear();
        tail.extend(bytes[bytes.len() - LOG_TAIL_BYTES..].iter().copied());
        return;
    }
    let overflow = tail
        .len()
        .saturating_add(bytes.len())
        .saturating_sub(LOG_TAIL_BYTES);
    tail.drain(..overflow);
    tail.extend(bytes.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    #[cfg(unix)]
    use std::sync::{Arc, Mutex};
    #[cfg(unix)]
    use tempfile::TempDir;

    #[cfg(unix)]
    struct ScriptedLauncher {
        scripts: Mutex<VecDeque<String>>,
        launches: Arc<AtomicUsize>,
    }

    #[cfg(unix)]
    impl ProcessLauncher for ScriptedLauncher {
        fn spawn(&self, _command: &mut Command) -> io::Result<Child> {
            let script = self
                .scripts
                .lock()
                .expect("scripted launcher mutex")
                .pop_front()
                .expect("one script per launch");
            self.launches.fetch_add(1, AtomicOrdering::Relaxed);
            pipeline_command("/bin/sh")
                .args(["-c", &script])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
        }
    }

    #[cfg(unix)]
    fn fake_job(directory: &TempDir, name: &str, script: &str) -> JobRequest {
        let input = directory.path().join(format!("{name}.png"));
        fs::write(&input, b"input").expect("fake input");
        JobRequest {
            pipeline: PipelineDefinition {
                id: super::super::PipelineId::new(1),
                name: String::from("Fake pipeline"),
                program: PipelineProgram::Command {
                    executable: PathBuf::from("/bin/sh"),
                    arguments: vec![
                        String::from("-c"),
                        script.to_owned(),
                        String::from("fake"),
                        String::from("{input}"),
                        String::from("{output_dir}"),
                    ],
                },
                triggers: Vec::new(),
                output_directory: Some(directory.path().join("output")),
                document_version: 1,
                steps: Vec::new(),
                folder_name: String::from("fake-pipeline"),
            },
            input,
        }
    }

    #[cfg(unix)]
    #[test]
    fn manual_depth_job_passes_the_export_path_with_increment_policy() {
        let directory = TempDir::new().expect("temp dir");
        let input = directory.path().join("export.png");
        fs::write(&input, b"image").expect("input");
        let mut pipeline =
            PipelineDefinition::new(String::from("Estimate Depth")).expect("pipeline definition");
        pipeline.output_directory = Some(directory.path().to_path_buf());
        pipeline.steps = vec![
            super::super::StepEntry {
                enabled: true,
                step: serde_json::json!({"task":"estimate_depth"}),
            },
            super::super::StepEntry {
                enabled: true,
                step: serde_json::json!({"task":"save","suffix":""}),
            },
        ];
        let document = pipeline.render_document(1).expect("pipeline document");
        let job = Job {
            id: JobId(1),
            kind: JobKind::Run(JobRequest {
                pipeline,
                input: input.clone(),
            }),
            fingerprint: 0,
            document: Arc::from(document),
        };

        let (command, output_directory) =
            prepare_command(&job, &directory.path().join("data")).expect("prepared command");
        let arguments: Vec<String> = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();

        assert_eq!(arguments[0..3], ["run", "--pipeline", "-"]);
        assert_eq!(arguments[3], "--output");
        assert_eq!(arguments[4], input.to_string_lossy());
        assert_eq!(arguments[5..7], ["--on-exists", "increment"]);
        assert_eq!(arguments[7], input.to_string_lossy());
        assert!(output_directory.is_none());
        assert!(job.document.contains("\"suffix\":\"\""));
    }

    #[cfg(unix)]
    fn collect_until(queue: &RunQueue, count: usize) -> Vec<QueueEvent> {
        let started = Instant::now();
        let mut events = Vec::new();
        while events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    QueueEvent::Finished { .. }
                        | QueueEvent::Failed { .. }
                        | QueueEvent::Cancelled { .. }
                )
            })
            .count()
            < count
        {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "queue events timed out: {events:?}"
            );
            match queue.poll().expect("queue poll") {
                Some(event) => events.push(event),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        events
    }

    #[cfg(unix)]
    #[test]
    fn command_jobs_execute_sequentially_in_fifo_order() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            false,
        )
        .expect("queue starts");
        let script = "mkdir \"$2/active\" || exit 17; sleep 0.1; rmdir \"$2/active\"";
        let first = queue
            .enqueue(fake_job(&directory, "first", script))
            .expect("first queued");
        let second = queue
            .enqueue(fake_job(&directory, "second", script))
            .expect("second queued");

        let events = collect_until(&queue, 2);

        let started: Vec<JobId> = events
            .iter()
            .filter_map(|event| match event {
                QueueEvent::Started { job } => Some(*job),
                _ => None,
            })
            .collect();
        let finished: Vec<JobId> = events
            .iter()
            .filter_map(|event| match event {
                QueueEvent::Finished { job, .. } => Some(*job),
                _ => None,
            })
            .collect();
        assert_eq!(started, vec![first, second]);
        assert_eq!(finished, vec![first, second]);
        assert!(
            events
                .iter()
                .filter_map(|event| match event {
                    QueueEvent::Finished {
                        output_directory, ..
                    } => Some(output_directory),
                    _ => None,
                })
                .all(|directory| directory
                    .as_ref()
                    .is_some_and(|path| path.ends_with("output")))
        );
    }

    #[cfg(unix)]
    #[test]
    fn scripted_launcher_emits_events_and_never_overlaps_jobs() {
        let directory = TempDir::new().expect("temp dir");
        let marker = directory.path().join("active");
        let script = format!(
            "mkdir '{}' || exit 17; printf '%s\\n' '{{\"event\":\"job_started\",\"steps\":1}}' '{{\"event\":\"step_started\",\"index\":0,\"task\":\"fake\"}}'; sleep 0.05; rmdir '{}'",
            marker.display(),
            marker.display()
        );
        let launches = Arc::new(AtomicUsize::new(0));
        let queue = RunQueue::with_launcher(
            egui::Context::default(),
            directory.path().join("data"),
            false,
            Box::new(ScriptedLauncher {
                scripts: Mutex::new(VecDeque::from([script.clone(), script])),
                launches: Arc::clone(&launches),
            }),
        )
        .expect("queue starts");
        let first = queue
            .enqueue(fake_job(&directory, "first", "exit 1"))
            .expect("first queued");
        let second = queue
            .enqueue(fake_job(&directory, "second", "exit 1"))
            .expect("second queued");

        let events = collect_until(&queue, 2);

        assert_eq!(launches.load(AtomicOrdering::Relaxed), 2);
        assert_eq!(
            events
                .iter()
                .filter_map(|event| match event {
                    QueueEvent::Finished { job, .. } => Some(*job),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec![first, second]
        );
        assert!(events.iter().any(|event| matches!(
            event,
            QueueEvent::StepStarted {
                job,
                index: 0,
                count: 1,
                task
            } if *job == first && task == "fake"
        )));
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_interrupts_a_program_not_reading_its_document() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::with_launcher(
            egui::Context::default(),
            directory.path().join("data"),
            false,
            Box::new(ScriptedLauncher {
                scripts: Mutex::new(VecDeque::from([String::from("exec sleep 3")])),
                launches: Arc::new(AtomicUsize::new(0)),
            }),
        )
        .expect("queue starts");
        let mut pipeline =
            PipelineDefinition::new(String::from("Large document")).expect("definition");
        pipeline.steps.push(super::super::StepEntry {
            enabled: true,
            step: serde_json::json!({"task":"future","payload":"x".repeat(1_000_000)}),
        });
        let input = directory.path().join("input.png");
        fs::write(&input, b"input").expect("input");
        let job = queue
            .enqueue(JobRequest { pipeline, input })
            .expect("queued");
        let started = wait_for_start(&queue, job);

        queue.cancel(job).expect("cancel");
        let events = collect_until(&queue, 1);

        assert!(
            events
                .iter()
                .any(|event| matches!(event, QueueEvent::Cancelled { job: id } if *id == job))
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    fn wait_for_start(queue: &RunQueue, job: JobId) -> Instant {
        let started = Instant::now();
        while !matches!(queue.poll().expect("poll"), Some(QueueEvent::Started { job: id }) if id == job)
        {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "job did not start"
            );
            thread::sleep(Duration::from_millis(5));
        }
        started
    }

    #[cfg(unix)]
    fn assert_running_job_cancels_promptly(script: &str) {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            false,
        )
        .expect("queue starts");
        let job = queue
            .enqueue(fake_job(&directory, "first", script))
            .expect("queued");
        let started = wait_for_start(&queue, job);

        queue.cancel(job).expect("cancel request");
        let events = collect_until(&queue, 1);

        assert!(
            events
                .iter()
                .any(|event| matches!(event, QueueEvent::Cancelled { job: id } if *id == job))
        );
        assert!(started.elapsed() < Duration::from_secs(2));
        queue.shutdown().expect("shutdown");
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_is_prompt_when_a_grandchild_holds_the_pipes() {
        assert_running_job_cancels_promptly("sleep 30; true");
    }

    #[cfg(unix)]
    #[test]
    fn finished_job_does_not_wait_for_a_grandchild_holding_the_pipes() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            false,
        )
        .expect("queue starts");
        let job = queue
            .enqueue(fake_job(&directory, "first", "sleep 10 & exit 0"))
            .expect("queued");
        let started = wait_for_start(&queue, job);

        let events = collect_until(&queue, 1);

        assert!(
            events
                .iter()
                .any(|event| matches!(event, QueueEvent::Finished { job: id, .. } if *id == job))
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        queue.shutdown().expect("shutdown");
    }

    #[cfg(unix)]
    #[test]
    fn paused_queue_suppresses_duplicate_waiting_jobs() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            true,
        )
        .expect("queue starts");
        let request = fake_job(&directory, "first", "exit 0");
        let first = queue.enqueue(request.clone()).expect("first queued");
        let duplicate = queue.enqueue(request).expect("duplicate submitted");
        thread::sleep(Duration::from_millis(50));
        let mut before_resume = Vec::new();
        while let Some(event) = queue.poll().expect("queue poll") {
            before_resume.push(event);
        }
        assert!(
            before_resume
                .iter()
                .any(|event| matches!(event, QueueEvent::Duplicate { job } if *job == duplicate))
        );
        assert!(
            !before_resume
                .iter()
                .any(|event| matches!(event, QueueEvent::Started { .. }))
        );

        queue.set_paused(false).expect("resume");
        let after_resume = collect_until(&queue, 1);

        assert!(
            after_resume
                .iter()
                .any(|event| matches!(event, QueueEvent::Finished { job, .. } if *job == first))
        );
    }

    #[cfg(unix)]
    #[test]
    fn running_job_can_be_cancelled_and_worker_shuts_down_promptly() {
        assert_running_job_cancels_promptly("exec sleep 3");
    }

    #[cfg(unix)]
    #[test]
    fn waiting_job_can_be_removed_without_starting() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            true,
        )
        .expect("queue starts");
        let job = queue
            .enqueue(fake_job(&directory, "waiting", "exit 0"))
            .expect("queued");

        queue.cancel(job).expect("cancel request");
        let events = collect_until(&queue, 1);

        assert!(events.iter().any(
            |event| matches!(event, QueueEvent::Cancelled { job: cancelled } if *cancelled == job)
        ));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, QueueEvent::Started { .. }))
        );
        queue.shutdown().expect("shutdown");
    }

    #[cfg(unix)]
    #[test]
    fn shutdown_kills_running_job_and_discards_waiting_jobs() {
        let directory = TempDir::new().expect("temp dir");
        let queue = RunQueue::new(
            egui::Context::default(),
            directory.path().join("data"),
            false,
        )
        .expect("queue starts");
        let first = queue
            .enqueue(fake_job(&directory, "running", "exec sleep 3"))
            .expect("first queued");
        let second = queue
            .enqueue(fake_job(&directory, "waiting", "exit 0"))
            .expect("second queued");
        let events = queue.events.clone();
        let started = Instant::now();
        loop {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "job did not start"
            );
            if matches!(events.try_recv(), Ok(QueueEvent::Started { job }) if job == first) {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        queue.shutdown().expect("shutdown");
        let remaining: Vec<QueueEvent> = events.try_iter().collect();

        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            remaining
                .iter()
                .any(|event| matches!(event, QueueEvent::Cancelled { job } if *job == first))
        );
        assert!(
            !remaining
                .iter()
                .any(|event| matches!(event, QueueEvent::Started { job } if *job == second))
        );
    }

    #[test]
    fn log_tail_keeps_only_latest_bytes() {
        let mut tail = VecDeque::new();
        append_tail(&mut tail, &vec![b'a'; LOG_TAIL_BYTES]);
        append_tail(&mut tail, b"last");
        assert_eq!(tail.len(), LOG_TAIL_BYTES);
        assert!(
            tail.iter()
                .rev()
                .take(4)
                .copied()
                .eq(b"last".iter().rev().copied())
        );
    }

    #[test]
    fn stderr_reader_keeps_only_latest_bytes() {
        let mut source = vec![b'a'; LOG_TAIL_BYTES + 20];
        source.extend_from_slice(b"last");

        let tail = read_tail(std::io::Cursor::new(source));

        assert_eq!(tail.len(), LOG_TAIL_BYTES);
        assert!(tail.ends_with(b"last"));
    }

    #[test]
    fn queued_jobs_share_one_document_for_the_same_revision() {
        let queue = RunQueue::new(egui::Context::default(), PathBuf::from("unused"), true)
            .expect("queue starts");
        let definition = PipelineDefinition::new(String::from("Shared")).expect("definition");
        let request = JobRequest {
            pipeline: definition.clone(),
            input: PathBuf::from("first.png"),
        };
        queue.enqueue(request).expect("first queued");
        let first = queue
            .document_cache
            .lock()
            .expect("cache")
            .get(&definition.id)
            .expect("cached document")
            .1
            .upgrade()
            .expect("queued document is live");
        queue
            .enqueue(JobRequest {
                pipeline: definition.clone(),
                input: PathBuf::from("second.png"),
            })
            .expect("second queued");
        let second = queue
            .document_cache
            .lock()
            .expect("cache")
            .get(&definition.id)
            .expect("cached document")
            .1
            .upgrade()
            .expect("queued document is live");

        assert!(Arc::ptr_eq(&first, &second));
        queue.shutdown().expect("shutdown");
    }

    #[test]
    fn output_lines_survive_invalid_utf8() {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let output = b"\xff\xfe\n{\"event\":\"job_started\"}\r\nlast".as_slice();

        forward_lines(output, &sender);

        let lines: Vec<String> = receiver
            .try_iter()
            .map_while(|event| match event {
                PipeEvent::Line(line) => Some(line),
                PipeEvent::Eof => None,
            })
            .collect();
        assert_eq!(
            lines,
            ["\u{fffd}\u{fffd}", r#"{"event":"job_started"}"#, "last"]
        );
    }

    #[test]
    fn fingerprint_tracks_definition_changes() {
        let definition = PipelineDefinition::new(String::from("Hashed")).expect("definition");
        let mut changed = definition.clone();
        changed.document_version += 1;

        let original = fingerprint(&definition);

        assert_eq!(original, fingerprint(&definition.clone()));
        assert_ne!(original, fingerprint(&changed));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_output_directory_can_be_queued() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let queue = RunQueue::new(egui::Context::default(), PathBuf::from("unused"), true)
            .expect("queue starts");
        let mut definition = PipelineDefinition::new(String::from("Raw")).expect("definition");
        definition.output_directory = Some(PathBuf::from(OsString::from_vec(vec![0xff])));

        let result = queue.fetch(definition);

        assert!(result.is_ok());
        queue.shutdown().expect("shutdown");
    }

    #[test]
    fn malformed_lines_are_preserved_and_unknown_events_ignored() {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let repaint = egui::Context::default();
        let mut state = PipeState::default();
        parse_event(JobId(1), "not json", &mut state, &sender, &repaint);
        parse_event(
            JobId(1),
            r#"{"event":"future"}"#,
            &mut state,
            &sender,
            &repaint,
        );
        assert_eq!(
            state.log_tail.into_iter().collect::<Vec<_>>(),
            b"not json\n"
        );
        assert!(receiver.is_empty());
    }

    #[test]
    fn step_events_use_job_started_count() {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let repaint = egui::Context::default();
        let mut state = PipeState::default();

        for line in [
            r#"{"event":"job_started","steps":3}"#,
            r#"{"event":"step_started","index":1,"task":"upscale"}"#,
        ] {
            parse_event(JobId(1), line, &mut state, &sender, &repaint);
        }

        assert_eq!(state.step_count, 3);
        assert!(matches!(
            receiver.try_recv(),
            Ok(QueueEvent::StepStarted { count: 3, .. })
        ));
    }
}
