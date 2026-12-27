//! A native page's program (SET-103).

use std::io::{BufRead as _, Write as _};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::{Driver, Event, FromPage, Page, ToPage};

/// What a running page waits for.
#[derive(Debug)]
pub enum Input {
    Message(ToPage),
    Woken,
    /// Settings is gone, or wants the page gone.
    End,
}

/// Run `page` on this thread with what comes from `inputs`, until [`Input::End`], or `send` returns
/// false. `wake` is a sender of the same channel.
pub fn run<P: Page>(
    page: P,
    inputs: &Receiver<Input>,
    wake: Sender<Input>,
    mut send: impl FnMut(FromPage) -> bool,
) {
    let waker = Arc::new(move || {
        // An error means the page has ended.
        let _ = wake.send(Input::Woken);
    });
    let mut driver = Driver::new(page, Some(waker));
    let mut started = false;
    'page: while let Ok(input) = inputs.recv() {
        let message = match input {
            Input::Message(m) => m,
            // What was woken before the start is seen at the start.
            Input::Woken if !started => continue,
            Input::Woken => ToPage::Event(Event::Woken),
            Input::End => break,
        };
        started = true;
        for answer in driver.message(message) {
            if !send(answer) {
                break 'page;
            }
        }
    }
    driver.stop();
}

/// Be a page: the whole `main` of a native page's program. Standard input and output are for the
/// messages; print to standard error only. Returns when Settings closes the page.
pub fn serve(page: impl Page) -> std::io::Result<()> {
    let (tx, rx) = channel();
    let from_settings = tx.clone();
    std::thread::Builder::new()
        .name("messages".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let message = line
                    .map_err(|e| e.to_string())
                    .and_then(|l| serde_json::from_str(&l).map_err(|e| e.to_string()));
                match message {
                    Ok(m) => {
                        if from_settings.send(Input::Message(m)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        eprintln!("a message this page cannot read: {e}");
                        break;
                    }
                }
            }
            let _ = from_settings.send(Input::End);
        })?;
    let mut failed = None;
    run(page, &rx, tx, |answer| {
        let written = serde_json::to_string(&answer)
            .map_err(std::io::Error::other)
            .and_then(|line| {
                let mut out = std::io::stdout().lock();
                writeln!(out, "{line}")?;
                out.flush()
            });
        match written {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        }
    });
    match failed {
        // Settings has closed the page.
        Some(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Context, Level, View};

    struct Threaded {
        found: Arc<std::sync::atomic::AtomicBool>,
        stopped: Sender<()>,
    }

    impl Page for Threaded {
        fn start(&mut self, cx: &mut Context) {
            let (found, wake) = (self.found.clone(), cx.waker().unwrap());
            std::thread::spawn(move || {
                found.store(true, std::sync::atomic::Ordering::SeqCst);
                wake();
            });
        }
        fn render(&mut self, _: &mut Context) -> View {
            let found = self.found.load(std::sync::atomic::Ordering::SeqCst);
            View::new().status(Level::Info, if found { "found" } else { "looking" })
        }
        fn stop(&mut self) {
            self.stopped.send(()).unwrap();
        }
    }

    #[test]
    fn a_page_is_woken_from_its_thread_and_stopped() {
        let (tx, rx) = channel();
        let (stopped, was_stopped) = channel();
        let start = ToPage::Start { settings: vec![] };
        tx.send(Input::Message(start)).unwrap();
        let page = Threaded {
            found: Arc::default(),
            stopped,
        };
        let end = tx.clone();
        run(page, &rx, tx, |answer| {
            if let FromPage::View(v) = answer
                && v.status.unwrap().text == "found"
            {
                end.send(Input::End).unwrap();
            }
            true
        });
        was_stopped.try_recv().unwrap();
    }
}
