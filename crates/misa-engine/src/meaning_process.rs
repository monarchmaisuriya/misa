//! Runs the search model in a process of its own.
//!
//! macOS keeps freed blocks of the model's size for the process that used them,
//! and that store grows each time the model is loaded: 12 loads left 687 MB
//! behind. A process that ends gives everything back. A crash in the model
//! also cannot stop recording.
//!
//! ```text
//! recorder -- length, text ------------------> this program, started again
//!          <- ok or not, length, vector ------ (one answer per text, and one
//!                                               when the model is loaded)
//! ```

use crate::shared_meaning_model::TextToVector;
use anyhow::{bail, ensure, Context, Result};
use misa_meaning::{MeaningModel, ModelFiles};
use std::ffi::OsString;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The arguments that make this program do one of the two jobs. The model's
/// folder follows.
pub const DOWNLOAD_ARG: &str = "download-search-model";
pub const RUN_ARG: &str = "run-search-model";

/// Longer messages mean that the two sides lost step.
const MAX_MESSAGE: u32 = 16 * 1024 * 1024;

/// How long loading the model may take. It reads 415 MB from disk.
pub const LOAD_WITHIN: Duration = Duration::from_secs(120);
/// How long one text may take. A text takes well under a second.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// How to start this program again.
#[derive(Clone)]
pub struct ModelProgram {
    pub program: PathBuf,
    pub model_dir: PathBuf,
    /// A process that takes longer to answer one text is ended.
    pub answer_within: Duration,
}

impl ModelProgram {
    pub fn new(program: PathBuf, model_dir: PathBuf) -> Self {
        Self {
            program,
            model_dir,
            answer_within: ANSWER_WITHIN,
        }
    }

    fn command(&self, job: &str) -> Command {
        let mut command = Command::new(&self.program);
        command.arg(job).arg(&self.model_dir).stdin(Stdio::piped());
        command
    }

    /// Starts the process and waits until the model is loaded.
    pub fn start(&self) -> Result<ModelProcess> {
        let mut child = self
            .command(RUN_ARG)
            .stdout(Stdio::piped())
            .spawn()
            .context("could not start the search model")?;
        let (Some(texts), Some(answers)) = (child.stdin.take(), child.stdout.take()) else {
            bail!("the search model has no input or output");
        };
        let mut process = ModelProcess {
            child,
            texts: BufWriter::new(texts),
            answers: BufReader::new(answers),
            answer_within: self.answer_within,
        };
        process.answer_within(LOAD_WITHIN)?;
        Ok(process)
    }

    /// Downloads and prepares the model's files. Stops when dropped.
    pub async fn download(&self) -> Result<()> {
        let mut command = tokio::process::Command::from(self.command(DOWNLOAD_ARG));
        let mut child = command.stderr(Stdio::piped()).kill_on_drop(true).spawn()?;
        // Held open: the process stops when it closes.
        let _stdin = child.stdin.take();
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

/// The running process. It ends when this is dropped, or when the recorder does.
pub struct ModelProcess {
    child: Child,
    texts: BufWriter<ChildStdin>,
    answers: BufReader<ChildStdout>,
    answer_within: Duration,
}

impl ModelProcess {
    /// The next answer. A process that hangs holds the model, and with it
    /// every search and the worker, so it is ended when `limit` passes.
    fn answer_within(&mut self, limit: Duration) -> Result<Vec<u8>> {
        let pid = self.child.id() as libc::pid_t;
        let (answered, waiting) = mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let late = waiting.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
            if late {
                // Only `drop` waits for the process, so `pid` is still this
                // process and not a new one with the same number.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            late
        });
        let answer = self.answer();
        drop(answered);
        if watchdog.join().unwrap_or(false) {
            bail!("the search model did not answer within {} s", limit.as_secs());
        }
        answer
    }

    fn answer(&mut self) -> Result<Vec<u8>> {
        let mut ok = [0];
        self.answers.read_exact(&mut ok).context("the search model stopped")?;
        let answer = read_message(&mut self.answers)?.context("the search model stopped")?;
        ensure!(ok[0] == 1, "{}", String::from_utf8_lossy(&answer));
        Ok(answer)
    }
}

impl TextToVector for ModelProcess {
    fn vector(&mut self, text: &str) -> Result<Vec<u8>> {
        write_message(&mut self.texts, text.as_bytes()).context("the search model stopped")?;
        self.answer_within(self.answer_within)
    }
}

impl Drop for ModelProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Does the job that `args` ask for, or returns `None` when they ask for
/// something else.
pub fn run_job(args: &[OsString]) -> Option<Result<()>> {
    let [_, job, dir] = args else {
        return None;
    };
    if job == RUN_ARG {
        Some(answer_texts(Path::new(dir), io::stdin().lock(), io::stdout().lock()))
    } else if job == DOWNLOAD_ARG {
        Some(download_until_input_closes(Path::new(dir)))
    } else {
        None
    }
}

fn answer_texts(dir: &Path, mut texts: impl Read, answers: impl Write) -> Result<()> {
    let mut answers = BufWriter::new(answers);
    let mut send = |answer: Result<Vec<u8>>| {
        let (ok, bytes) = match answer {
            Ok(bytes) => (1, bytes),
            Err(error) => (0, format!("{error:#}").into_bytes()),
        };
        answers.write_all(&[ok])?;
        write_message(&mut answers, &bytes)
    };
    let mut model = match MeaningModel::load(&ModelFiles::in_dir(dir)) {
        Ok(model) => model,
        Err(error) => return Ok(send(Err(error))?),
    };
    send(Ok(Vec::new()))?;
    while let Some(text) = read_message(&mut texts)? {
        let text = String::from_utf8(text)?;
        send(model.embed(&text).map(|vector| vector.0))?;
    }
    Ok(())
}

fn download_until_input_closes(dir: &Path) -> Result<()> {
    // The recorder may end without a chance to stop this process.
    std::thread::spawn(|| {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        std::process::exit(1);
    });
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(ModelFiles::in_dir(dir).ensure_present())
}

fn write_message(out: &mut impl Write, message: &[u8]) -> io::Result<()> {
    let length = u32::try_from(message.len()).map_err(io::Error::other)?;
    out.write_all(&length.to_le_bytes())?;
    out.write_all(message)?;
    out.flush()
}

/// The next message, or `None` when the other side closed.
fn read_message(input: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match input.read_exact(&mut length) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    }
    let length = u32::from_le_bytes(length);
    ensure!(length <= MAX_MESSAGE, "a message of {length} bytes is not possible");
    let mut message = vec![0; length as usize];
    input.read_exact(&mut message)?;
    Ok(Some(message))
}
