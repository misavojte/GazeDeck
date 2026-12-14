//! Reading a row stream file (`*.jsonl.zst`): the one reader of what `recording` writes, shared by
//! the offline readers and the writer's own tests.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

/// A row stream that could not be read: the file, and why.
#[derive(Debug, thiserror::Error)]
pub enum RowStreamError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, #[source] source: std::io::Error },

    #[error("{path}: {source}")]
    Json { path: PathBuf, #[source] source: serde_json::Error },
}

/// Read a zstd-compressed JSONL file, one `T` per line.
///
/// A missing file or a corrupt row followed by valid rows is an error. A truncated compressed stream (writer panic, power loss) or a final partial line is not: the rows that parsed return with `complete = false` (the footer's `integrity` says why a stream is short).
pub fn read_jsonl_zst<T: DeserializeOwned>(path: &Path) -> Result<(Vec<T>, bool), RowStreamError> {
    read_jsonl_zst_where(path, |_| true)
}

/// As [`read_jsonl_zst`], keeping only rows `keep` accepts: a few rows of a large file never hold the rest in memory.
pub fn read_jsonl_zst_where<T: DeserializeOwned>(path: &Path, mut keep: impl FnMut(&T) -> bool) -> Result<(Vec<T>, bool), RowStreamError> {
    let file = File::open(path)
        .map_err(|e| RowStreamError::Io { path: path.to_path_buf(), source: e })?;

    let decoder = zstd::stream::read::Decoder::new(file)
        .map_err(|e| RowStreamError::Io { path: path.to_path_buf(), source: e })?;

    let reader = BufReader::new(decoder);
    let mut lines = reader.lines().peekable();

    let mut rows = Vec::new();
    let mut complete = true;

    while let Some(item) = lines.next() {
        match item {
            Err(_io_err) => {
                // Truncated compressed stream: keep what parsed.
                complete = false;
                break;
            }
            Ok(line) => {
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<T>(&line) {
                    Ok(row) => {
                        if keep(&row) {
                            rows.push(row);
                        }
                    }
                    Err(e) => {
                        // A valid row after this one: it was corrupt mid-stream, an error. Otherwise it was the final row cut short: not an error.
                        let more_valid_data_follows = matches!(lines.peek(), Some(Ok(_)));
                        if more_valid_data_follows {
                            return Err(RowStreamError::Json { path: path.to_path_buf(), source: e });
                        }
                        complete = false;
                        break;
                    }
                }
            }
        }
    }

    Ok((rows, complete))
}
