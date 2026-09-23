use indicatif::{ProgressBar, ProgressStyle};

const COUNT_TEMPLATE: &str = "{msg} [{bar:32}] {pos}/{len} ({eta})";
const BYTES_TEMPLATE: &str = "{msg} [{bar:32}] {bytes}/{total_bytes} ({bytes_per_sec}, {eta})";

#[must_use]
pub fn count_progress(len: u64, message: String) -> ProgressBar {
    styled(len, message, COUNT_TEMPLATE)
}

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
    fn progress_bars_carry_length_and_message() {
        let tiles = count_progress(12, String::from("upscaling"));
        let download = byte_progress(4096, String::from("model"));

        assert_eq!(tiles.length(), Some(12));
        assert_eq!(tiles.message(), "upscaling");
        assert_eq!(download.length(), Some(4096));
    }
}
