//! Result queries (README.md, "Result queries", and docs/query.md).
//!
//! `--query` and `--query-file` select one jq-style filter, run by the
//! embedded jaq interpreter. The filter is compiled before any request or
//! local change, so syntax errors exit 2 having done nothing. It is then
//! evaluated on the decoded result, before rendering:
//!
//! - One output is rendered as is, several as an array, and none as `[]`.
//! - Evaluation runs in a worker process: this binary started again with an
//!   empty environment, holding only the filter and the result. The worker
//!   aborts itself past [`MEMORY_LIMIT`] of heap, and the parent stops it
//!   once compiling and evaluating have taken [`TIME_LIMIT`]. Evaluation
//!   errors and both limits exit 6 with nothing on stdout.
//! - When the command already changed something, the error says so.

pub mod budget;
pub mod engine;

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CliError, ExitStatus, Result};

/// Time allowed to compile and evaluate a filter.
pub const TIME_LIMIT: Duration = Duration::from_secs(5);
/// Heap allowed to the worker that evaluates a filter.
pub const MEMORY_LIMIT: usize = 128 * 1024 * 1024;

/// The argument that starts this binary as a query worker.
pub const WORKER_ARG: &str = "__trello-query-worker";
/// Set, with [`WORKER_ARG`], only in a worker's environment.
const WORKER_ENV: &str = "TRELLO_CLI_QUERY_WORKER";
/// Stack for evaluation, so deep but bounded recursion does not overflow.
const WORKER_STACK: usize = 64 * 1024 * 1024;

/// A compiled filter and where it came from.
#[derive(Debug, Clone)]
pub struct Query {
    source: String,
    /// Time already spent compiling, counted against [`TIME_LIMIT`].
    compile_time: Duration,
}

/// What a worker receives on stdin.
#[derive(Serialize, Deserialize)]
struct Request {
    filter: String,
    input: Value,
}

/// What a worker writes to stdout.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Response {
    Outputs(Vec<Value>),
    Error(String),
}

impl Query {
    /// Compile `source`. A syntax error or unknown name exits 2.
    pub fn compile(source: impl Into<String>) -> Result<Self> {
        let source = source.into();
        let start = Instant::now();
        engine::compile(&source)
            .map_err(|error| CliError::usage(format!("invalid query: {error}")))?;
        Ok(Self {
            source,
            compile_time: start.elapsed(),
        })
    }

    /// The filter selected by `--query` or `--query-file`, compiled. `stdin`
    /// supplies `--query-file -`.
    pub fn from_options(
        query: Option<&str>,
        query_file: Option<&str>,
        stdin: &mut dyn Read,
    ) -> Result<Option<Self>> {
        let source = match (query, query_file) {
            (Some(query), _) => query.to_owned(),
            (None, Some("-")) => {
                let mut text = String::new();
                stdin.read_to_string(&mut text).map_err(|error| {
                    CliError::local("cannot read the query from stdin").with_source(error)
                })?;
                text
            }
            (None, Some(path)) => std::fs::read_to_string(path).map_err(|error| {
                CliError::local(format!("cannot read query file {path}")).with_source(error)
            })?,
            (None, None) => return Ok(None),
        };
        Self::compile(source).map(Some)
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluate the filter on `input` in a worker process. `changed` says
    /// whether the command already changed something, for the error message.
    pub fn apply(&self, input: Value, changed: bool) -> Result<Value> {
        let budget = TIME_LIMIT.saturating_sub(self.compile_time);
        let outputs = run_worker(&self.source, input, budget).map_err(|error| {
            if changed {
                error.with_note(
                    "the command completed and its changes were made; only the query failed",
                )
            } else {
                error
            }
        })?;
        Ok(collect(outputs))
    }
}

/// One output as is, several as an array, none as `[]`.
pub fn collect(mut outputs: Vec<Value>) -> Value {
    if outputs.len() == 1 {
        outputs.remove(0)
    } else {
        Value::Array(outputs)
    }
}

fn query_error(message: impl Into<String>) -> CliError {
    CliError::new(ExitStatus::Query, message)
}

/// Evaluate `filter` on `input` in a new worker process, allowing it
/// `budget` of wall time.
fn run_worker(filter: &str, input: Value, budget: Duration) -> Result<Vec<Value>> {
    let request = serde_json::to_vec(&Request {
        filter: filter.to_owned(),
        input,
    })
    .map_err(|error| CliError::local("cannot encode the query input").with_source(error))?;

    let program = std::env::current_exe().map_err(|error| {
        CliError::local("cannot locate the trello executable").with_source(error)
    })?;
    let mut command = Command::new(program);
    command
        .arg(WORKER_ARG)
        // The filter sees nothing of this process's environment.
        .env_clear()
        .env(WORKER_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    // Coverage builds (`cargo llvm-cov` sets `cfg(coverage)`) need the
    // profile path, or the worker's counts are lost. Release builds never
    // pass it on.
    #[cfg(coverage)]
    if let Some(path) = std::env::var_os("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", path);
    }
    let start = Instant::now();
    let mut child = command
        .spawn()
        .map_err(|error| CliError::local("cannot start the query worker").with_source(error))?;

    let mut stdin = child.stdin.take().expect("stdin is piped");
    let writer = std::thread::spawn(move || {
        // The worker may stop early; its exit status explains why.
        let _ = stdin.write_all(&request);
    });
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let stderr_reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() >= budget => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(error) => {
                let _ = child.kill();
                return Err(CliError::local("cannot wait for the query worker").with_source(error));
            }
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(query_error(format!(
            "the query exceeded its {}-second time limit",
            TIME_LIMIT.as_secs()
        )));
    };
    let _ = writer.join();
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();

    if stderr.contains(budget::EXCEEDED_MARKER) {
        return Err(query_error(format!(
            "the query exceeded its {} MiB memory limit",
            MEMORY_LIMIT / (1024 * 1024)
        )));
    }
    if !status.success() {
        let detail = stderr
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("");
        let mut error = query_error("the query worker stopped unexpectedly");
        if !detail.is_empty() {
            error = error.with_note(detail.trim().to_owned());
        }
        return Err(error);
    }
    match serde_json::from_slice::<Response>(&stdout) {
        Ok(Response::Outputs(outputs)) => Ok(outputs),
        Ok(Response::Error(message)) => Err(query_error(format!("query failed: {message}"))),
        Err(error) => Err(query_error("the query result could not be read").with_source(error)),
    }
}

/// Whether this process was started as a query worker.
pub fn is_worker(args: &[std::ffi::OsString]) -> bool {
    args.len() == 2
        && args[1] == WORKER_ARG
        && std::env::var_os(WORKER_ENV).is_some_and(|value| value == "1")
}

/// The worker: read a [`Request`] from stdin, evaluate it under the memory
/// limit, and write a [`Response`] to stdout. Returns the exit code.
pub fn worker_main() -> u8 {
    budget::limit(MEMORY_LIMIT);
    let response = std::thread::Builder::new()
        .stack_size(WORKER_STACK)
        .spawn(|| {
            let request: Request = match serde_json::from_reader(std::io::stdin().lock()) {
                Ok(request) => request,
                Err(error) => return Response::Error(format!("invalid worker input: {error}")),
            };
            match engine::evaluate(&request.filter, &request.input) {
                Ok(outputs) => Response::Outputs(outputs),
                Err(error) => Response::Error(error),
            }
        })
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::other("query evaluation panicked"))
        });
    let response = match response {
        Ok(response) => response,
        Err(error) => Response::Error(error.to_string()),
    };
    let mut stdout = std::io::stdout().lock();
    match serde_json::to_writer(&mut stdout, &response)
        .and_then(|()| stdout.flush().map_err(serde_json::Error::io))
    {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
