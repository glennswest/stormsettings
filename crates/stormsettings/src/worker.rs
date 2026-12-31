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
    /// Disconnected once the page has ended.
    ended: Option<Receiver<()>>,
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
        let (ending, ended) = channel::<()>();
        let started = match source {
            Source::BuiltIn(make) => {
                let (make, wake) = (make.clone(), tx.clone());
                let listener = listener.clone();
                thread(id, move || {
                    let _ending = ending;
                    let page = Boxed(make());
                    stormsettings_api::run(page, &rx, wake, |m| listener(Said::Page(m)));
                })
                .map(|()| None)
            }
            Source::Program(path) => program(id, path, rx, &listener, ending).map(Some),
            Source::Wasm(path, access) => {
                let (path, access) = (path.clone(), access.clone());
                let listener = listener.clone();
                thread(id, move || {
                    let _ending = ending;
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
            ended: Some(ended),
        }
    }

    /// Have the page end. What is returned is disconnected once it has.
    pub fn end(mut self) -> Option<Receiver<()>> {
        self.ended.take()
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
    ending: Sender<()>,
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
        let _ending = ending;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{self, Fixture, PATIENCE, wait};
    use stormsettings_api::{Capability, Event, View};

    struct Run {
        worker: Worker,
        said: Receiver<Said>,
    }

    fn run(source: &Source) -> Run {
        let (tx, said) = channel();
        let worker = Worker::start("example", source, Arc::new(move |s| tx.send(s).is_ok()));
        worker.send(ToPage::Start { settings: vec![] });
        Run { worker, said }
    }

    fn component(access: &[Capability]) -> Source {
        Source::Wasm(
            example::component().to_owned(),
            access.iter().cloned().collect(),
        )
    }

    fn program() -> Source {
        Source::Program(example::program().to_owned())
    }

    fn opened(argument: impl Into<String>) -> Event {
        Event::Opened {
            argument: Some(argument.into()),
        }
    }

    fn said_in(view: &View) -> &str {
        view.status.as_ref().map_or("", |s| s.text.as_str())
    }

    impl Run {
        fn event(&self, event: Event) {
            self.worker.send(ToPage::Event(event));
        }

        /// All it sends until its view says `text`.
        fn until(&self, text: &str) -> Vec<FromPage> {
            let mut all = Vec::new();
            loop {
                match self.said.recv_timeout(PATIENCE).unwrap() {
                    Said::Page(m) => {
                        let last = matches!(&m, FromPage::View(v) if said_in(v) == text);
                        all.push(m);
                        if last {
                            return all;
                        }
                    }
                    Said::Stopped(why) => panic!("stopped before it said {text}: {why}"),
                }
            }
        }

        /// Its next view that says something else than `before`.
        fn next(&self, before: &str) -> String {
            loop {
                match self.said.recv_timeout(PATIENCE).unwrap() {
                    Said::Page(FromPage::View(v)) if said_in(&v) != before => {
                        return said_in(&v).to_owned();
                    }
                    Said::Page(_) => {}
                    Said::Stopped(why) => panic!("stopped: {why}"),
                }
            }
        }

        fn stopped(&self) -> String {
            loop {
                if let Said::Stopped(why) = self.said.recv_timeout(PATIENCE).unwrap() {
                    return why;
                }
            }
        }
    }

    #[test]
    fn set_101_a_a_program_and_a_component_give_the_same_views() {
        let answers = |source: &Source| {
            let run = run(source);
            let id = |s: &str| s.to_owned();
            let click = |s: &str| Event::Clicked { id: s.into() };
            for event in [
                opened("here"),
                Event::Switched {
                    id: id("lamp"),
                    on: true,
                },
                Event::Chosen {
                    id: id("colour"),
                    index: 2,
                },
                Event::Number {
                    id: id("number"),
                    value: 7,
                },
                Event::Edited {
                    id: id("text"),
                    text: id("typed"),
                },
                click("ask"),
                Event::DialogClosed,
                click("ask"),
                click("yes"),
                Event::BlockPressed {
                    id: id("blocks"),
                    block: id("two"),
                },
                Event::BlockMoved {
                    id: id("blocks"),
                    block: id("two"),
                    x: 12.5,
                    y: 40.0,
                },
                opened("set=Ada"),
                click("link"),
                click("fast"),
                Event::Tick,
                Event::Tick,
                Event::Left,
                Event::Submitted {
                    id: id("text"),
                    text: id("the end"),
                },
            ] {
                run.event(event);
            }
            run.until("Got the end")
        };
        let of_program = answers(&program());
        assert!(of_program.len() > 12, "{of_program:?}");
        assert_eq!(of_program, answers(&component(&[])));
    }

    #[test]
    fn set_103_a_a_program_that_ends_is_told() {
        let run = run(&program());
        run.until("Ready");
        run.event(opened("do=end"));
        let why = run.stopped();
        assert!(why.starts_with("its program ended"), "{why}");
    }

    #[test]
    fn set_103_what_is_no_message_ends_a_program() {
        let run = run(&Source::Program("/bin/cat".into()));
        let why = run.stopped();
        assert!(why.contains("no message"), "{why}");
        let nothing = self::run(&Source::Program("/nowhere/page".into()));
        assert!(nothing.stopped().starts_with("it cannot be started"));
    }

    #[test]
    fn set_104_a_a_component_is_stopped_at_its_limits() {
        for (how, why) in [
            ("do=loop", "it took too long to answer"),
            ("do=memory", "it used more than 64 MiB of memory"),
        ] {
            let run = run(&component(&[]));
            run.until("Ready");
            run.event(opened(how));
            assert_eq!(run.stopped(), why, "{how}");
        }
    }

    #[test]
    fn set_104_b_a_component_that_goes_is_stopped_first() {
        let started = run(&component(&[]));
        started.until("Ready");
        // The page then fails in `Page::stop`, which only a call of it can show.
        started.event(opened("do=stop"));
        let Run { worker, said } = started;
        let ended = worker.end().unwrap();
        let why = wait("the page's stop", || match said.try_recv() {
            Ok(Said::Stopped(why)) => Some(why),
            _ => None,
        });
        assert!(why.starts_with("it failed"), "{why}");
        assert_eq!(
            ended.recv_timeout(PATIENCE),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );

        // One that does not fail ends in silence.
        let Run { worker, said } = run(&component(&[]));
        drop(worker);
        let last = std::iter::from_fn(|| said.recv_timeout(PATIENCE).ok()).last();
        assert!(!matches!(last, Some(Said::Stopped(_))), "{last:?}");
    }

    #[test]
    fn set_105_a_a_component_reaches_what_it_was_granted() {
        let fixture = Fixture::new();
        let file = fixture.path("user/note");
        std::fs::write(&file, "hello\n").unwrap();
        let read = format!("read={}", file.display());

        let without = run(&component(&[]));
        without.until("Ready");
        without.event(opened(&read));
        assert_eq!(without.next("Ready"), "Refused; write false");
        without.event(opened("call=org.freedesktop.DBus"));
        assert_eq!(
            without.next("Refused; write false"),
            "the page may not use this service"
        );
        without.event(opened("goes on"));
        without.until("Opened with goes on");

        let with = run(&component(&[Capability::Files(fixture.path("user"))]));
        with.until("Ready");
        with.event(opened(&read));
        assert_eq!(with.next("Ready"), "Read hello; write false");
        assert!(!fixture.path("user/note.new").exists());
        // Beside the directory is not below it.
        std::fs::write(fixture.path("secret"), "x").unwrap();
        let outside = format!("read={}/../secret", fixture.path("user").display());
        with.event(opened(outside));
        assert_eq!(with.next("Read hello; write false"), "Refused; write false");
    }

    #[test]
    fn set_118_a_a_page_that_sends_too_much_is_stopped() {
        let huge = run(&program());
        huge.until("Ready");
        huge.event(opened("do=huge"));
        assert!(huge.stopped().contains("larger than"));
        for source in [program(), component(&[])] {
            let rows = run(&source);
            rows.until("Ready");
            rows.event(opened("do=rows"));
            assert!(rows.stopped().contains("more than 2000"));
        }
    }
}
