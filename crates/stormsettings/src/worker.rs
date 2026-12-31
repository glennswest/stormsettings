//! Runs a page away from the window: a built-in one on a thread, a program (SET-103), or a Wasm
//! component (SET-104). All take the same messages, and none is ever waited for (SET-118).

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use stormsettings_api::{FromPage, Input, MAX_MESSAGE, Page, ToPage};
use tracing::{debug, warn};

use crate::wasm;

/// What a worker tells.
#[derive(Debug)]
pub enum Said {
    Page(FromPage),
    /// The page runs no more, and why. The last thing it tells.
    Stopped(String),
}

/// Takes what a worker tells, on any thread. Returns false when nobody listens any more.
pub type Listener = Arc<dyn Fn(Said) -> bool + Send + Sync>;

/// Makes a built-in page.
pub type Make = Arc<dyn Fn() -> Box<dyn Page + Send> + Send + Sync>;

/// What to run.
#[derive(Clone)]
pub enum Source {
    BuiltIn(Make),
    Program(PathBuf),
    Wasm(PathBuf, wasm::Access),
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltIn(_) => f.write_str("BuiltIn"),
            Self::Program(p) => write!(f, "Program({})", p.display()),
            Self::Wasm(p, _) => write!(f, "Wasm({})", p.display()),
        }
    }
}

/// How long a program has to end after its input is closed.
const TO_END: Duration = Duration::from_secs(2);

/// A running page; it ends when this is dropped.
pub struct Worker {
    to: Option<Sender<Input>>,
    child: Option<Arc<Mutex<Child>>>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("program", &self.child.is_some())
            .finish_non_exhaustive()
    }
}

struct Boxed(Box<dyn Page + Send>);

impl Page for Boxed {
    fn start(&mut self, cx: &mut stormsettings_api::Context) {
        self.0.start(cx);
    }
    fn available(&mut self, cx: &mut stormsettings_api::Context) -> bool {
        self.0.available(cx)
    }
    fn render(&mut self, cx: &mut stormsettings_api::Context) -> stormsettings_api::View {
        self.0.render(cx)
    }
    fn handle(&mut self, event: stormsettings_api::Event, cx: &mut stormsettings_api::Context) {
        self.0.handle(event, cx);
    }
    fn stop(&mut self) {
        self.0.stop();
    }
}

impl Worker {
    /// Start the page. That it cannot be started is told as a stop.
    pub fn start(id: &str, source: &Source, listener: Listener) -> Self {
        let (tx, rx) = channel();
        let started = match source {
            Source::BuiltIn(make) => {
                let (make, wake) = (make.clone(), tx.clone());
                let listener = listener.clone();
                thread(id, move || {
                    let page = Boxed(make());
                    stormsettings_api::run(page, &rx, wake, |m| listener(Said::Page(m)));
                })
                .map(|()| None)
            }
            Source::Program(path) => program(id, path, rx, &listener).map(Some),
            Source::Wasm(path, access) => {
                let (path, access) = (path.clone(), access.clone());
                let listener = listener.clone();
                thread(id, move || {
                    if let Err(why) = component(&path, access, &rx, &listener) {
                        listener(Said::Stopped(why));
                    }
                })
                .map(|()| None)
            }
        };
        let child = started.unwrap_or_else(|e| {
            listener(Said::Stopped(format!("it cannot be started: {e}")));
            None
        });
        Self {
            to: Some(tx),
            child,
        }
    }

    pub fn send(&self, message: ToPage) {
        if let Some(to) = &self.to {
            // An error means the page has stopped, which the listener was told.
            let _ = to.send(Input::Message(message));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            let _ = to.send(Input::End);
        }
        let Some(child) = self.child.take() else {
            return;
        };
        let reap = move || {
            let end = Instant::now() + TO_END;
            loop {
                let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
                match child.try_wait() {
                    Ok(None) if Instant::now() < end => {}
                    Ok(None) => {
                        warn!(pid = child.id(), "a page's program does not end; killed");
                        let _ = child.kill();
                        let _ = child.wait();
                        return;
                    }
                    Ok(Some(_)) | Err(_) => return,
                }
                drop(child);
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        if let Err(e) = thread("reaper", reap) {
            warn!(%e, "no thread to end a page's program");
        }
    }
}

fn thread(name: &str, work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(format!("page {name}"))
        .spawn(work)
        .map(|_| ())
}

fn end_child(child: &Arc<Mutex<Child>>) {
    let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = child.kill();
    let _ = child.wait();
}

fn program(
    id: &str,
    path: &Path,
    rx: Receiver<Input>,
    listener: &Listener,
) -> std::io::Result<Arc<Mutex<Child>>> {
    let mut child = Command::new(path)
        .current_dir(path.parent().unwrap_or(Path::new("/")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    debug!(id, pid = child.id(), "started a page's program");
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::other("it has no pipes"));
    };
    let child = Arc::new(Mutex::new(child));
    if let Err(e) = thread(id, move || {
        while let Ok(input) = rx.recv() {
            let message = match input {
                Input::Message(m) => m,
                Input::Woken => continue,
                Input::End => return,
            };
            let Ok(mut line) = serde_json::to_vec(&message) else {
                continue;
            };
            line.push(b'\n');
            // The reader tells that the program ended.
            if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                return;
            }
        }
    }) {
        end_child(&child);
        return Err(e);
    }
    let (reaped, listener) = (child.clone(), listener.clone());
    if let Err(e) = thread(id, move || {
        let why = read(stdout, &listener);
        // It may still run, having closed its output or said something else.
        let mut child = reaped.lock().unwrap_or_else(PoisonError::into_inner);
        let ended = match why {
            Ok(()) => {
                let end = Instant::now() + Duration::from_millis(500);
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break format!("its program ended ({status})"),
                        Ok(None) if Instant::now() < end => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        _ => break "its program closed its output".to_owned(),
                    }
                }
            }
            Err(why) => why,
        };
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        listener(Said::Stopped(ended));
    }) {
        end_child(&child);
        return Err(e);
    }
    Ok(child)
}

/// Read a program's messages until it closes its output.
fn read(stdout: ChildStdout, listener: &Listener) -> Result<(), String> {
    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut stdout)
            .take(MAX_MESSAGE as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Ok(());
        }
        if !tell(&line, listener)? {
            return Ok(());
        }
    }
}

/// Hand on one message of a page, once it is seen to be one that can be shown.
fn tell(message: &[u8], listener: &Listener) -> Result<bool, String> {
    if message.len() > MAX_MESSAGE {
        return Err(format!("it sent a message larger than {MAX_MESSAGE} bytes"));
    }
    let message: FromPage = serde_json::from_slice(message)
        .map_err(|e| format!("it sent something that is no message: {e}"))?;
    if let FromPage::View(view) = &message {
        view.check().map_err(|e| e.to_string())?;
    }
    Ok(listener(Said::Page(message)))
}

fn component(
    path: &Path,
    access: wasm::Access,
    rx: &Receiver<Input>,
    listener: &Listener,
) -> Result<(), String> {
    let mut page = wasm::Component::load(path, access)?;
    let result = (|| {
        while let Ok(input) = rx.recv() {
            let message = match input {
                Input::Message(m) => m,
                Input::Woken => continue,
                Input::End => break,
            };
            let message = serde_json::to_string(&message).map_err(|e| e.to_string())?;
            for answer in page.message(&message)? {
                if !tell(answer.as_bytes(), listener)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    })();
    // A trapped component cannot reliably run its cleanup; otherwise honor the Page lifecycle.
    if result.is_ok() {
        page.stop()?;
    }
    result
}
