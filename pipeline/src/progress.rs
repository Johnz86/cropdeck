use indicatif::{ProgressBar, ProgressStyle};

const BYTES_TEMPLATE: &str = "{msg} [{bar:32}] {bytes}/{total_bytes} ({bytes_per_sec}, {eta})";

#[must_use]
pub fn byte_progress(len: u64, message: String) -> ProgressBar {
    styled(len, message, BYTES_TEMPLATE)
}

fn styled(len: u64, message: String, template: &str) -> ProgressBar {
    let style = ProgressStyle::with_template(template)
        .expect("progress template is valid")
        .progress_chars("=> ");
    ProgressBar::new(len)
        .with_style(style)
        .with_message(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_progress_carries_length() {
        let download = byte_progress(4096, String::from("model"));

        assert_eq!(download.length(), Some(4096));
    }
}
