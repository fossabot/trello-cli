//! File transfers (SPECIFICATION.md, "Flag mapping and encoding" and
//! "Transfers and redirects").
//!
//! - Uploads: `multipart/form-data` bodies built from file flags and
//!   `--form name=value` entries. A form value `@path` sends a file, `@@`
//!   sends a literal leading `@`, and `@-` (stdin) is refused.
//! - Downloads: `--download <path|->` streams a binary response to a new
//!   file or to stdout. A file download needs an existing parent directory
//!   and an absent destination. Bytes are staged in a temporary file next
//!   to the destination, which a retry discards, and published with a
//!   rename that never overwrites; a failed download leaves no file.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::{CliError, Result};
use crate::http::{DownloadSink, RequestBody};

/// The media type of every upload body.
pub const MULTIPART: &str = "multipart/form-data";

/// One part of a multipart body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text { name: String, value: String },
    File { name: String, path: PathBuf },
}

impl Part {
    pub fn name(&self) -> &str {
        match self {
            Part::Text { name, .. } | Part::File { name, .. } => name,
        }
    }
}

/// Parse a `--form name=value` entry.
pub fn parse_form(entry: &str) -> Result<Part> {
    let (name, value) = entry.split_once('=').ok_or_else(|| {
        CliError::usage(format!("--form {entry:?} must have the form name=value"))
    })?;
    if name.is_empty() {
        return Err(CliError::usage(format!(
            "--form {entry:?} has an empty name"
        )));
    }
    let name = name.to_owned();
    Ok(match value.strip_prefix('@') {
        Some(rest) if rest.starts_with('@') => Part::Text {
            name,
            value: rest.to_owned(),
        },
        Some("-") => {
            return Err(CliError::usage(format!(
                "--form {name}=@- cannot read stdin; give a file path"
            )));
        }
        Some("") => {
            return Err(CliError::usage(format!(
                "--form {name}=@ needs a file path after @, or @@ for a literal @"
            )));
        }
        Some(path) => Part::File {
            name,
            path: PathBuf::from(path),
        },
        None => Part::Text {
            name,
            value: value.to_owned(),
        },
    })
}

/// The file a file flag such as `--file` names. Stdin is refused, as for
/// `--form name=@-`.
pub fn file_part(name: &str, flag: &str, path: &str) -> Result<Part> {
    if path == "-" {
        return Err(CliError::usage(format!(
            "--{flag} cannot read stdin; give a file path"
        )));
    }
    if path.is_empty() {
        return Err(CliError::usage(format!("--{flag} needs a file path")));
    }
    Ok(Part::File {
        name: name.to_owned(),
        path: PathBuf::from(path),
    })
}

/// Encode `parts` as a `multipart/form-data` body, reading each file.
/// An unreadable file exits 1.
pub fn encode(parts: &[Part]) -> Result<RequestBody> {
    let mut contents = Vec::with_capacity(parts.len());
    for part in parts {
        contents.push(match part {
            Part::Text { value, .. } => value.as_bytes().to_vec(),
            Part::File { path, .. } => std::fs::read(path).map_err(|error| {
                CliError::local(format!("cannot read upload file {}", path.display()))
                    .with_source(error)
            })?,
        });
    }
    let boundary = boundary(&contents);
    let mut body = Vec::new();
    for (part, content) in parts.iter().zip(&contents) {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        let name = quote(part.name());
        match part {
            Part::Text { .. } => body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            ),
            Part::File { path, .. } => {
                let file_name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_owned());
                body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{}\"\r\n\
                         Content-Type: application/octet-stream\r\n\r\n",
                        quote(&file_name)
                    )
                    .as_bytes(),
                );
            }
        }
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(RequestBody::raw(
        format!("{MULTIPART}; boundary={boundary}"),
        body,
    ))
}

/// A boundary that occurs in no part's content.
fn boundary(contents: &[Vec<u8>]) -> String {
    let state = RandomState::new();
    (0u64..)
        .map(|attempt| {
            let mut high = state.build_hasher();
            high.write_u64(attempt);
            let mut low = state.build_hasher();
            low.write_u64(!attempt);
            format!("trello-cli-{:016x}{:016x}", high.finish(), low.finish())
        })
        .find(|candidate| {
            let needle = candidate.as_bytes();
            !contents
                .iter()
                .any(|content| content.windows(needle.len()).any(|window| window == needle))
        })
        .expect("an unbounded search finds a boundary")
}

/// A name or file name inside a quoted header parameter, with `"`, CR, and
/// LF percent-encoded as RFC 7578 describes.
fn quote(text: &str) -> String {
    text.replace('"', "%22")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Where `--download` writes the response body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Stdout,
    File(PathBuf),
}

impl Destination {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "-" => Ok(Self::Stdout),
            "" => Err(CliError::usage(
                "--download needs a file path, or - for stdout",
            )),
            path => Ok(Self::File(PathBuf::from(path))),
        }
    }

    /// The destination as the user wrote it: a path, or `-`.
    pub fn label(&self) -> String {
        match self {
            Self::Stdout => "-".to_owned(),
            Self::File(path) => path.display().to_string(),
        }
    }

    /// For a file: the parent directory must exist and the destination must
    /// not. Either failure exits 1. Nothing is created.
    pub fn check(&self) -> Result<()> {
        let Self::File(path) = self else {
            return Ok(());
        };
        let parent = parent_dir(path);
        if !parent.is_dir() {
            return Err(CliError::local(format!(
                "cannot download to {}: directory {} does not exist",
                path.display(),
                parent.display()
            )));
        }
        if path.symlink_metadata().is_ok() {
            return Err(CliError::local(format!(
                "cannot download to {}: it already exists",
                path.display()
            ))
            .with_note("downloads never overwrite; choose a new path"));
        }
        Ok(())
    }
}

/// The directory a file is created in; `.` for a bare file name.
fn parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Streams a download to stdout. Once a byte is written, the download
/// cannot be retried.
pub struct StdoutSink<W: Write> {
    out: W,
    written: u64,
}

impl<W: Write> StdoutSink<W> {
    pub fn new(out: W) -> Self {
        Self { out, written: 0 }
    }

    pub fn finish(mut self) -> Result<u64> {
        self.out.flush().map_err(write_error)?;
        Ok(self.written)
    }
}

/// The note for a stdout download that failed after writing.
pub const INCOMPLETE_STDOUT: &str =
    "the download had already written bytes to stdout, which may be incomplete";

impl<W: Write> DownloadSink for StdoutSink<W> {
    fn restart(&mut self) -> std::result::Result<(), String> {
        if self.written > 0 {
            Err(INCOMPLETE_STDOUT.to_owned())
        } else {
            Ok(())
        }
    }

    fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.out.write_all(chunk).map_err(write_error)?;
        self.written += chunk.len() as u64;
        Ok(())
    }
}

fn write_error(error: std::io::Error) -> CliError {
    CliError::local("cannot write the download to stdout").with_source(error)
}

/// Stages a download in the destination's directory and publishes it
/// without overwriting. Dropping it before [`finish`](Self::finish)
/// removes the staged file.
pub struct FileSink {
    path: PathBuf,
    staged: NamedTempFile,
    written: u64,
}

impl FileSink {
    /// Check the destination and create the staging file.
    pub fn create(path: &Path) -> Result<Self> {
        Destination::File(path.to_path_buf()).check()?;
        Ok(Self {
            path: path.to_path_buf(),
            staged: stage(path)?,
            written: 0,
        })
    }

    /// Publish the staged file at the destination, failing with exit 1 if
    /// something appeared there meanwhile. Returns the bytes written.
    pub fn finish(self) -> Result<u64> {
        let Self {
            path,
            staged,
            written,
        } = self;
        staged
            .as_file()
            .sync_all()
            .map_err(|error| file_error(&path, error))?;
        staged.persist_noclobber(&path).map_err(|error| {
            let exists = error.error.kind() == std::io::ErrorKind::AlreadyExists;
            let error = CliError::local(format!("cannot save the download to {}", path.display()))
                .with_source(error.error);
            if exists {
                error.with_note("the file appeared during the download; downloads never overwrite")
            } else {
                error
            }
        })?;
        Ok(written)
    }
}

fn stage(path: &Path) -> Result<NamedTempFile> {
    tempfile::Builder::new()
        .prefix(".trello-download-")
        .tempfile_in(parent_dir(path))
        .map_err(|error| file_error(path, error))
}

fn file_error(path: &Path, error: std::io::Error) -> CliError {
    CliError::local(format!("cannot write the download to {}", path.display())).with_source(error)
}

impl DownloadSink for FileSink {
    fn restart(&mut self) -> std::result::Result<(), String> {
        // Replacing the staged file deletes the failed attempt's bytes.
        self.staged = stage(&self.path).map_err(|error| error.to_string())?;
        self.written = 0;
        Ok(())
    }

    fn write(&mut self, chunk: &[u8]) -> Result<()> {
        self.staged
            .write_all(chunk)
            .map_err(|error| file_error(&self.path, error))?;
        self.written += chunk.len() as u64;
        Ok(())
    }
}

/// How long a successful download was, for the stderr summary.
pub fn describe_size(bytes: u64) -> String {
    match bytes {
        1 => "1 byte".to_owned(),
        n => format!("{n} bytes"),
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
