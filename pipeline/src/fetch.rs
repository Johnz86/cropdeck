use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::assets::ModelAsset;
use crate::error::PipelineError;
use crate::imaging::ensure_parent_dir;
use crate::progress::byte_progress;
use crate::staging::staging_file;

const SHARED_FILE_MODE: u32 = 0o644;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const MINIMUM_DOWNLOAD_SECONDS: u64 = 300;
const MINIMUM_DOWNLOAD_BYTES_PER_SECOND: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FetchOutcome {
    AlreadyPresent,
    Downloaded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum FetchEvent {
    DownloadStarted {
        model: String,
    },
    DownloadProgress {
        model: String,
        received: u64,
        total: u64,
    },
    DownloadFinished {
        model: String,
    },
}

pub trait ByteSource {
    fn open(&self, asset: &'static ModelAsset) -> Result<Box<dyn Read + Send>, PipelineError>;
}

impl ByteSource for Agent {
    fn open(&self, asset: &'static ModelAsset) -> Result<Box<dyn Read + Send>, PipelineError> {
        let url = asset.url;
        let response = self
            .get(url)
            .config()
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .timeout_recv_body(Some(download_budget(asset.size_bytes)))
            .build()
            .call()
            .map_err(|source| PipelineError::Http {
                url: url.to_owned(),
                source: Box::new(source),
            })?;
        if !response.status().is_success() {
            return Err(PipelineError::HttpStatus {
                url: url.to_owned(),
                status: response.status().as_u16(),
                body: String::new(),
            });
        }
        Ok(Box::new(response.into_body().into_reader()))
    }
}

pub fn fetch_asset(
    source: &dyn ByteSource,
    models_dir: &Path,
    asset: &'static ModelAsset,
) -> Result<FetchOutcome, PipelineError> {
    fetch_asset_with(source, models_dir, asset, &mut |_| {})
}

pub fn fetch_asset_with(
    source: &dyn ByteSource,
    models_dir: &Path,
    asset: &'static ModelAsset,
    emit: &mut dyn FnMut(FetchEvent),
) -> Result<FetchOutcome, PipelineError> {
    let path = models_dir.join(asset.relative_path);
    emit(FetchEvent::DownloadStarted {
        model: asset.name.to_owned(),
    });
    if path.is_file() && sha256_file(&path)? == asset.sha256 {
        emit(FetchEvent::DownloadFinished {
            model: asset.name.to_owned(),
        });
        return Ok(FetchOutcome::AlreadyPresent);
    }
    ensure_parent_dir(&path)?;
    let directory = path.parent().unwrap_or(models_dir);
    let staging =
        staging_file(directory, "", SHARED_FILE_MODE).map_err(PipelineError::io_at(directory))?;
    let digest = download(source, asset, staging.as_file(), emit)?;
    if digest != asset.sha256 {
        return Err(PipelineError::ChecksumMismatch {
            path,
            expected: asset.sha256,
            actual: digest,
        });
    }
    staging.persist(&path).map_err(|error| PipelineError::Io {
        path,
        source: error.error,
    })?;
    emit(FetchEvent::DownloadFinished {
        model: asset.name.to_owned(),
    });
    Ok(FetchOutcome::Downloaded)
}

fn download(
    source: &dyn ByteSource,
    asset: &'static ModelAsset,
    file: &File,
    emit: &mut dyn FnMut(FetchEvent),
) -> Result<String, PipelineError> {
    let mut writer = HashingWriter::new(BufWriter::new(file));
    let progress = byte_progress(asset.size_bytes, asset.name.to_owned());
    let mut received = 0u64;
    let mut reader = progress.wrap_read(source.open(asset)?);
    let mut buffer = [0u8; 64 * 1024];
    let copied = (|| -> io::Result<()> {
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            writer.write_all(&buffer[..count])?;
            received += count as u64;
            emit(FetchEvent::DownloadProgress {
                model: asset.name.to_owned(),
                received,
                total: asset.size_bytes,
            });
        }
        writer.flush()
    })();
    progress.finish_and_clear();
    copied.map_err(|source| PipelineError::Download {
        url: asset.url,
        source,
    })?;
    Ok(writer.hex_digest())
}

fn download_budget(size_bytes: u64) -> Duration {
    Duration::from_secs(MINIMUM_DOWNLOAD_SECONDS + size_bytes / MINIMUM_DOWNLOAD_BYTES_PER_SECOND)
}

fn sha256_file(path: &Path) -> Result<String, PipelineError> {
    let mut file = File::open(path).map_err(PipelineError::io_at(path))?;
    let mut writer = HashingWriter::new(io::sink());
    io::copy(&mut file, &mut writer).map_err(PipelineError::io_at(path))?;
    Ok(writer.hex_digest())
}

struct HashingWriter<W> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn hex_digest(self) -> String {
        self.hasher
            .finalize()
            .iter()
            .fold(String::with_capacity(64), |mut hex, byte| {
                write!(hex, "{byte:02x}").expect("writing to a string cannot fail");
                hex
            })
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.hasher.update(&buffer[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::io::Cursor;

    use tempfile::TempDir;

    use super::*;

    const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    static HELLO_ASSET: ModelAsset = ModelAsset {
        name: "hello",
        relative_path: "nested/hello.onnx",
        url: "https://example.invalid/hello.onnx",
        sha256: HELLO_SHA256,
        size_bytes: 5,
    };

    struct StaticSource {
        payload: &'static [u8],
        opened: Cell<usize>,
    }

    impl StaticSource {
        fn new(payload: &'static [u8]) -> Self {
            Self {
                payload,
                opened: Cell::new(0),
            }
        }
    }

    impl ByteSource for StaticSource {
        fn open(&self, _asset: &'static ModelAsset) -> Result<Box<dyn Read + Send>, PipelineError> {
            self.opened.set(self.opened.get() + 1);
            Ok(Box::new(Cursor::new(self.payload)))
        }
    }

    #[test]
    fn download_budget_allows_slow_links_but_stays_finite() {
        let small = download_budget(5);
        let large = download_budget(1_024 * 1_024 * 1_024);

        assert_eq!(small, Duration::from_secs(MINIMUM_DOWNLOAD_SECONDS));
        assert_eq!(
            large,
            Duration::from_secs(MINIMUM_DOWNLOAD_SECONDS + 16_384)
        );
    }

    #[test]
    fn downloads_verifies_and_then_skips_present_assets() {
        let dir = TempDir::new().expect("temp dir");
        let source = StaticSource::new(b"hello");

        let first = fetch_asset(&source, dir.path(), &HELLO_ASSET).expect("download");
        let second = fetch_asset(&source, dir.path(), &HELLO_ASSET).expect("verify");

        assert_eq!(first, FetchOutcome::Downloaded);
        assert_eq!(second, FetchOutcome::AlreadyPresent);
        assert_eq!(source.opened.get(), 1);
        assert_eq!(
            fs::read(dir.path().join("nested/hello.onnx")).expect("file"),
            b"hello"
        );
    }

    #[cfg(unix)]
    #[test]
    fn downloaded_models_are_readable_by_other_users() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().expect("temp dir");

        fetch_asset(&StaticSource::new(b"hello"), dir.path(), &HELLO_ASSET).expect("download");

        let mode = fs::metadata(dir.path().join("nested/hello.onnx"))
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o044, 0o044);
    }

    #[test]
    fn corrupted_download_is_rejected_and_removed() {
        let dir = TempDir::new().expect("temp dir");
        let source = StaticSource::new(b"jello");

        let result = fetch_asset(&source, dir.path(), &HELLO_ASSET);

        assert!(matches!(
            result,
            Err(PipelineError::ChecksumMismatch { .. })
        ));
        let leftovers = fs::read_dir(dir.path().join("nested"))
            .expect("dir")
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn stale_file_is_replaced() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("nested/hello.onnx");
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(&path, b"stale").expect("stale file");
        let source = StaticSource::new(b"hello");

        let outcome = fetch_asset(&source, dir.path(), &HELLO_ASSET).expect("download");

        assert_eq!(outcome, FetchOutcome::Downloaded);
        assert_eq!(sha256_file(&path).expect("hash"), HELLO_SHA256);
    }

    #[test]
    fn fetch_events_cover_download_and_cached_model() {
        let dir = TempDir::new().expect("temp dir");
        let source = StaticSource::new(b"hello");
        let mut first = Vec::new();
        let mut cached = Vec::new();

        fetch_asset_with(&source, dir.path(), &HELLO_ASSET, &mut |event| {
            first.push(event)
        })
        .expect("download");
        fetch_asset_with(&source, dir.path(), &HELLO_ASSET, &mut |event| {
            cached.push(event)
        })
        .expect("cached");

        assert!(matches!(
            first.first(),
            Some(FetchEvent::DownloadStarted { .. })
        ));
        assert!(matches!(
            first.last(),
            Some(FetchEvent::DownloadFinished { .. })
        ));
        assert!(first.iter().any(|event| matches!(
            event,
            FetchEvent::DownloadProgress {
                received: 5,
                total: 5,
                ..
            }
        )));
        assert_eq!(cached.len(), 2);
        assert!(matches!(cached[0], FetchEvent::DownloadStarted { .. }));
        assert!(matches!(cached[1], FetchEvent::DownloadFinished { .. }));
        assert_eq!(
            serde_json::to_value(&first[0]).expect("serialize event")["event"],
            "download_started"
        );
    }
}
