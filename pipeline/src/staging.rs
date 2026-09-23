use std::io;
use std::path::Path;

use tempfile::NamedTempFile;

#[cfg(unix)]
pub(crate) fn staging_file(directory: &Path, suffix: &str, mode: u32) -> io::Result<NamedTempFile> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .suffix(suffix)
        .permissions(std::fs::Permissions::from_mode(mode))
        .tempfile_in(directory)
}

#[cfg(not(unix))]
pub(crate) fn staging_file(
    directory: &Path,
    suffix: &str,
    _mode: u32,
) -> io::Result<NamedTempFile> {
    tempfile::Builder::new()
        .suffix(suffix)
        .tempfile_in(directory)
}
