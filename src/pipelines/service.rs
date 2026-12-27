use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use eframe::egui;
use serde::Deserialize;
use thiserror::Error;

use super::PipelineProgram;
use super::catalog::ProgramCatalog;
use super::process::{PIPE_DRAIN_GRACE, kill_process_tree, pipeline_command};

const SERVICE_TIMEOUT: Duration = Duration::from_secs(5);
const SERVICE_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServiceRequestId(pub u64);

#[derive(Debug)]
pub enum ServiceResponse {
    Described {
        id: ServiceRequestId,
        result: Result<ProgramCatalog, ServiceError>,
    },
    Validated {
        id: ServiceRequestId,
        result: Result<(), ServiceError>,
    },
    Checked {
        id: ServiceRequestId,
        result: Result<Option<u32>, ServiceError>,
    },
}

#[derive(Debug)]
enum ServiceRequest {
    Describe {
        id: ServiceRequestId,
        executable: Option<PathBuf>,
    },
    Validate {
        id: ServiceRequestId,
        executable: Option<PathBuf>,
        document: String,
    },
    Check {
        id: ServiceRequestId,
        program: PipelineProgram,
    },
}

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error("failed to start program service: {0}")]
    Start(#[source] std::io::Error),
    #[error("program service has stopped")]
    Stopped,
    #[error("could not prepare pipeline data directory {path}: {source}")]
    DataDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not launch pipeline program {path}: {source}")]
    Launch {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not communicate with pipeline program {path}: {source}")]
    Communicate {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("pipeline program returned invalid catalog: {0}")]
    Catalog(#[source] serde_json::Error),
    #[error("pipeline program speaks protocol {received}, expected 1")]
    Protocol { received: u32 },
    #[error("pipeline program reported document version 0")]
    DocumentVersion,
    #[error("pipeline program failed: {0}")]
    Program(String),
    #[error("pipeline document is invalid: {0}")]
    InvalidDocument(String),
    #[error("pipeline executable was not found: {0}")]
    ExecutableNotFound(PathBuf),
    #[error("pipeline program did not respond within five seconds: {0}")]
    Timeout(PathBuf),
    #[error("pipeline program exited but its child processes kept its pipes open: {0}")]
    PipesHeldOpen(PathBuf),
}

pub struct ProgramService {
    sender: Option<Sender<ServiceRequest>>,
    receiver: Receiver<ServiceResponse>,
    closing: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ProgramService {
    pub fn new(repaint: egui::Context, data_directory: PathBuf) -> Result<Self, ServiceError> {
        let (sender, requests) = crossbeam_channel::unbounded();
        let (responses, receiver) = crossbeam_channel::unbounded();
        let closing = Arc::new(AtomicBool::new(false));
        let worker_closing = Arc::clone(&closing);
        let worker = thread::Builder::new()
            .name(String::from("cropdeck-program-service"))
            .spawn(move || {
                service_worker(
                    requests,
                    responses,
                    repaint,
                    data_directory,
                    &worker_closing,
                );
            })
            .map_err(ServiceError::Start)?;
        Ok(Self {
            sender: Some(sender),
            receiver,
            closing,
            worker: Some(worker),
        })
    }

    pub fn describe(
        &self,
        id: ServiceRequestId,
        executable: Option<PathBuf>,
    ) -> Result<(), ServiceError> {
        self.send(ServiceRequest::Describe { id, executable })
    }

    pub fn validate(
        &self,
        id: ServiceRequestId,
        executable: Option<PathBuf>,
        document: String,
    ) -> Result<(), ServiceError> {
        self.send(ServiceRequest::Validate {
            id,
            executable,
            document,
        })
    }

    pub fn check(
        &self,
        id: ServiceRequestId,
        program: PipelineProgram,
    ) -> Result<(), ServiceError> {
        self.send(ServiceRequest::Check { id, program })
    }

    fn send(&self, request: ServiceRequest) -> Result<(), ServiceError> {
        self.sender
            .as_ref()
            .ok_or(ServiceError::Stopped)?
            .send(request)
            .map_err(|_| ServiceError::Stopped)
    }

    pub fn poll(&self) -> Result<Option<ServiceResponse>, ServiceError> {
        match self.receiver.try_recv() {
            Ok(response) => Ok(Some(response)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(ServiceError::Stopped),
        }
    }
}

impl Drop for ProgramService {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn service_worker(
    requests: Receiver<ServiceRequest>,
    responses: Sender<ServiceResponse>,
    repaint: egui::Context,
    data_directory: PathBuf,
    closing: &AtomicBool,
) {
    let mut catalog_cache = HashMap::<PathBuf, (Option<SystemTime>, ProgramCatalog)>::new();
    while let Ok(request) = requests.recv() {
        if closing.load(Ordering::Acquire) {
            break;
        }
        let response = match request {
            ServiceRequest::Describe { id, executable } => {
                let result =
                    describe_program(executable.as_deref(), &data_directory, &mut catalog_cache);
                ServiceResponse::Described { id, result }
            }
            ServiceRequest::Validate {
                id,
                executable,
                document,
            } => {
                let result = validate_document(executable.as_deref(), &data_directory, &document);
                ServiceResponse::Validated { id, result }
            }
            ServiceRequest::Check { id, program } => {
                let result = match program {
                    PipelineProgram::Protocol { executable } => {
                        describe_program(executable.as_deref(), &data_directory, &mut catalog_cache)
                            .map(|catalog| Some(catalog.document_version))
                    }
                    PipelineProgram::Command { executable, .. } => {
                        check_command(&executable, &data_directory).map(|()| None)
                    }
                };
                ServiceResponse::Checked { id, result }
            }
        };
        if responses.send(response).is_err() {
            break;
        }
        repaint.request_repaint();
    }
}

pub fn resolve_program(executable: Option<&Path>) -> PathBuf {
    if let Some(path) = executable {
        return path.to_path_buf();
    }
    if let Ok(current) = std::env::current_exe() {
        let bundled =
            current.with_file_name(format!("cropdeck-pipeline{}", std::env::consts::EXE_SUFFIX));
        if bundled.is_file() {
            return bundled;
        }
    }
    PathBuf::from(format!("cropdeck-pipeline{}", std::env::consts::EXE_SUFFIX))
}

fn command(
    executable: Option<&Path>,
    data_directory: &Path,
) -> Result<(PathBuf, Command), ServiceError> {
    fs::create_dir_all(data_directory).map_err(|source| ServiceError::DataDirectory {
        path: data_directory.to_path_buf(),
        source,
    })?;
    let path = resolve_program(executable);
    let mut command = pipeline_command(&path);
    command.current_dir(data_directory);
    Ok((path, command))
}

fn check_command(executable: &Path, data_directory: &Path) -> Result<(), ServiceError> {
    let candidate = if executable.is_absolute() || executable.components().count() > 1 {
        let path = if executable.is_absolute() {
            executable.to_path_buf()
        } else {
            data_directory.join(executable)
        };
        Some(path)
    } else {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|directory| {
                    if directory.is_absolute() {
                        directory.join(executable)
                    } else {
                        data_directory.join(directory).join(executable)
                    }
                })
                .find(|path| is_executable(path))
        })
    };
    if candidate.as_deref().is_some_and(is_executable) {
        Ok(())
    } else {
        Err(ServiceError::ExecutableNotFound(executable.to_path_buf()))
    }
}

#[cfg(windows)]
fn is_executable(path: &Path) -> bool {
    path.is_file() || (path.extension().is_none() && path.with_extension("exe").is_file())
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn describe_program(
    executable: Option<&Path>,
    data_directory: &Path,
    cache: &mut HashMap<PathBuf, (Option<SystemTime>, ProgramCatalog)>,
) -> Result<ProgramCatalog, ServiceError> {
    let (path, mut process) = command(executable, data_directory)?;
    let modified = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok();
    if let Some((cached_modified, catalog)) = cache.get(&path)
        && modified.is_some()
        && *cached_modified == modified
    {
        return Ok(catalog.clone());
    }
    process.arg("describe");
    let output = execute(process, &path, None)?;
    if !output.status.success() {
        return Err(ServiceError::Program(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let catalog: ProgramCatalog =
        serde_json::from_slice(&output.stdout).map_err(ServiceError::Catalog)?;
    if catalog.protocol != 1 {
        return Err(ServiceError::Protocol {
            received: catalog.protocol,
        });
    }
    if catalog.document_version == 0 {
        return Err(ServiceError::DocumentVersion);
    }
    cache.insert(path, (modified, catalog.clone()));
    Ok(catalog)
}

#[derive(Deserialize)]
struct ValidationError {
    error: String,
}

fn validate_document(
    executable: Option<&Path>,
    data_directory: &Path,
    document: &str,
) -> Result<(), ServiceError> {
    let (path, mut process) = command(executable, data_directory)?;
    process.args(["validate", "--pipeline", "-"]);
    let output = execute(process, &path, Some(document))?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(2) => {
            let message = serde_json::from_slice::<ValidationError>(&output.stdout).map_or_else(
                |_| String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                |value| value.error,
            );
            Err(ServiceError::InvalidDocument(message))
        }
        Some(_) | None => Err(ServiceError::Program(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        )),
    }
}

fn execute(process: Command, path: &Path, document: Option<&str>) -> Result<Output, ServiceError> {
    execute_with_timeout(process, path, document, SERVICE_TIMEOUT)
}

fn execute_with_timeout(
    mut process: Command,
    path: &Path,
    document: Option<&str>,
    timeout: Duration,
) -> Result<Output, ServiceError> {
    let mut child = process
        .stdin(document.map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| ServiceError::Launch {
            path: path.to_path_buf(),
            source,
        })?;
    let stdout = spawn_pipe_worker(child.stdout.take().expect("stdout was piped"), read_bounded);
    let stderr = spawn_pipe_worker(child.stderr.take().expect("stderr was piped"), read_bounded);
    let writer = document.map(|document| {
        let stdin = child
            .stdin
            .take()
            .expect("stdin was piped for the document");
        let document = document.to_owned();
        spawn_pipe_worker(stdin, move |mut stdin| stdin.write_all(document.as_bytes()))
    });
    let status = wait_with_timeout(&mut child, path, timeout)?;
    let deadline = Instant::now() + PIPE_DRAIN_GRACE;
    let write_result = writer.map(|writer| receive_before(&writer, deadline, path));
    let stdout = receive_before(&stdout, deadline, path)?;
    let stderr = receive_before(&stderr, deadline, path)?;
    if status.success()
        && let Some(write_result) = write_result
    {
        write_result?;
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn spawn_pipe_worker<P, T>(
    pipe: P,
    work: impl FnOnce(P) -> std::io::Result<T> + Send + 'static,
) -> Receiver<std::io::Result<T>>
where
    P: Send + 'static,
    T: Send + 'static,
{
    let (sender, receiver) = crossbeam_channel::bounded(1);
    thread::spawn(move || {
        let _ = sender.send(work(pipe));
    });
    receiver
}

fn wait_with_timeout(
    child: &mut Child,
    path: &Path,
    timeout: Duration,
) -> Result<ExitStatus, ServiceError> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if started.elapsed() < timeout => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                kill_process_tree(child);
                let _ = child.wait();
                return Err(ServiceError::Timeout(path.to_path_buf()));
            }
            Err(source) => {
                kill_process_tree(child);
                let _ = child.wait();
                return Err(ServiceError::Communicate {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }
}

fn receive_before<T>(
    receiver: &Receiver<std::io::Result<T>>,
    deadline: Instant,
    path: &Path,
) -> Result<T, ServiceError> {
    match receiver.recv_deadline(deadline) {
        Ok(result) => result.map_err(|source| ServiceError::Communicate {
            path: path.to_path_buf(),
            source,
        }),
        Err(RecvTimeoutError::Timeout) => Err(ServiceError::PipesHeldOpen(path.to_path_buf())),
        Err(RecvTimeoutError::Disconnected) => Err(ServiceError::Program(String::from(
            "pipeline pipe worker panicked",
        ))),
    }
}

fn read_bounded(mut input: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            return Ok(output);
        }
        let remaining = SERVICE_OUTPUT_LIMIT.saturating_sub(output.len());
        output.extend_from_slice(&buffer[..read.min(remaining)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::time::{Duration, Instant};
    #[cfg(unix)]
    use tempfile::TempDir;

    #[cfg(unix)]
    fn fake_program(directory: &TempDir, protocol: u32) -> PathBuf {
        let path = directory.path().join("fake-pipeline");
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in\n  describe) printf '%s\\n' '{{\"protocol\":{protocol},\"program\":{{\"name\":\"fake\",\"version\":\"1\"}},\"document_version\":2,\"tasks\":[]}}' ;;\n  validate) cat >/dev/null; exit 0 ;;\nesac\n"
        );
        fs::write(&path, script).expect("fake program");
        let mut permissions = fs::metadata(&path).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).expect("executable permissions");
        while let Err(error) = Command::new(&path).arg("probe").status() {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::ExecutableFileBusy,
                "fake program starts"
            );
            thread::sleep(Duration::from_millis(5));
        }
        path
    }

    #[cfg(unix)]
    #[test]
    fn worker_describes_and_validates_external_program() {
        let directory = TempDir::new().expect("temp dir");
        let executable = fake_program(&directory, 1);
        let service = ProgramService::new(egui::Context::default(), directory.path().join("data"))
            .expect("service starts");
        service
            .describe(ServiceRequestId(1), Some(executable.clone()))
            .expect("describe request");
        service
            .validate(ServiceRequestId(2), Some(executable), String::from("{}"))
            .expect("validate request");
        let started = Instant::now();
        let mut responses = Vec::new();
        while responses.len() < 2 {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "service timed out"
            );
            if let Some(response) = service.poll().expect("poll") {
                responses.push(response);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }

        assert!(matches!(
            &responses[0],
            ServiceResponse::Described { id: ServiceRequestId(1), result: Ok(catalog) }
                if catalog.document_version == 2
        ));
        assert!(matches!(
            &responses[1],
            ServiceResponse::Validated {
                id: ServiceRequestId(2),
                result: Ok(())
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn incompatible_protocol_is_rejected() {
        let directory = TempDir::new().expect("temp dir");
        let executable = fake_program(&directory, 2);
        let mut cache = HashMap::new();

        let result = describe_program(
            Some(&executable),
            &directory.path().join("data"),
            &mut cache,
        );

        assert!(matches!(
            result,
            Err(ServiceError::Protocol { received: 2 })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn closing_the_service_abandons_queued_requests() {
        let directory = TempDir::new().expect("temp dir");
        let service = ProgramService::new(egui::Context::default(), directory.path().join("data"))
            .expect("service starts");
        let script = directory.path().join("slow");
        fs::write(&script, "#!/bin/sh\nexec sleep 1\n").expect("slow program");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("permissions");
        for id in 0..6 {
            service
                .describe(ServiceRequestId(id), Some(script.clone()))
                .expect("describe request");
        }
        let started = Instant::now();

        drop(service);

        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[cfg(unix)]
    #[test]
    fn command_readiness_checks_executable_paths() {
        let directory = TempDir::new().expect("temp dir");
        let executable = fake_program(&directory, 1);

        assert!(check_command(&executable, directory.path()).is_ok());
        assert!(matches!(
            check_command(&directory.path().join("missing"), directory.path()),
            Err(ServiceError::ExecutableNotFound(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn stalled_program_is_killed_at_the_service_timeout() {
        let started = Instant::now();
        let mut process = pipeline_command("/bin/sh");
        process.args(["-c", "exec sleep 3"]);

        let result = execute_with_timeout(
            process,
            Path::new("/bin/sh"),
            None,
            Duration::from_millis(100),
        );

        assert!(matches!(result, Err(ServiceError::Timeout(_))));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn program_reading_stdin_without_a_document_sees_end_of_input() {
        let mut process = Command::new("/bin/sh");
        process.args(["-c", "cat; printf done"]);

        let output =
            execute_with_timeout(process, Path::new("/bin/sh"), None, Duration::from_secs(2))
                .expect("program finishes");

        assert!(output.status.success());
        assert_eq!(output.stdout, b"done");
    }

    #[cfg(unix)]
    #[test]
    fn stalled_program_with_a_grandchild_is_killed_at_the_service_timeout() {
        let started = Instant::now();
        let mut process = pipeline_command("/bin/sh");
        process.args(["-c", "sleep 30; true"]);

        let result = execute_with_timeout(
            process,
            Path::new("/bin/sh"),
            None,
            Duration::from_millis(100),
        );

        assert!(matches!(result, Err(ServiceError::Timeout(_))));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn grandchild_holding_pipes_after_exit_is_abandoned_after_the_grace() {
        let started = Instant::now();
        let mut process = pipeline_command("/bin/sh");
        process.args(["-c", "sleep 10 & exit 0"]);

        let result =
            execute_with_timeout(process, Path::new("/bin/sh"), None, Duration::from_secs(5));

        assert!(matches!(result, Err(ServiceError::PipesHeldOpen(_))));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn service_output_reader_drains_after_reaching_its_limit() {
        let input = vec![b'a'; SERVICE_OUTPUT_LIMIT + 10];

        let output = read_bounded(std::io::Cursor::new(input)).expect("read output");

        assert_eq!(output.len(), SERVICE_OUTPUT_LIMIT);
    }
}
