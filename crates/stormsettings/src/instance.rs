//! One Settings window per session (SET-111).
//!
//! The newest wins: it closes the one before and opens its own window. Only a program that was just
//! started has an activation token for its first window, so this is what brings Settings to the front
//! when the panel opens a page.

use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use tracing::warn;

/// The socket's name in `$XDG_RUNTIME_DIR`.
pub const SOCKET: &str = "stormsettings.sock";

/// How long the one before has to close.
const TO_CLOSE: Duration = Duration::from_secs(3);

const CLOSE: &[u8] = b"close\n";

/// Close the instance that listens at `socket`, if there is one, and listen there. `close` is called
/// when a later instance wants this one gone; this one then ends.
pub fn take_over(socket: &Path, close: impl Fn() + Send + 'static) -> std::io::Result<()> {
    if let Ok(mut before) = UnixStream::connect(socket) {
        before.set_read_timeout(Some(TO_CLOSE))?;
        // It answers nothing: the connection ends when it does.
        let asked = before.write_all(CLOSE);
        if let Err(e) = asked.and_then(|()| before.read(&mut [0]).map(|_| ())) {
            warn!(%e, "the Settings before this one did not close");
        }
    }
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(socket)?;
    std::thread::Builder::new()
        .name("instance".into())
        .spawn(move || {
            // Connections are kept until the process ends, which tells the other end.
            let mut kept = Vec::new();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let mut word = [0; CLOSE.len()];
                let read = stream
                    .set_read_timeout(Some(TO_CLOSE))
                    .and_then(|()| stream.read_exact(&mut word));
                if read.is_ok() && word == CLOSE {
                    kept.push(stream);
                    close();
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::{Fixture, wait};
    use std::process::{Child, Command, Stdio};

    /// Where a program of the test below listens; it is this test, run again.
    const AT: &str = "STORMSETTINGS_TEST_INSTANCE";

    #[test]
    fn set_111_a_the_newest_instance_stays() {
        if let Some(socket) = std::env::var_os(AT) {
            let socket = std::path::PathBuf::from(socket);
            take_over(&socket, || std::process::exit(7)).unwrap();
            std::fs::write(socket.with_extension(std::process::id().to_string()), "").unwrap();
            loop {
                std::thread::sleep(TO_CLOSE);
            }
        }
        let fixture = Fixture::new();
        let socket = fixture.path("s");
        let start = || -> Child {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "instance::tests::set_111_a_the_newest_instance_stays",
                ])
                .env(AT, &socket)
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let up = socket.with_extension(child.id().to_string());
            wait("the instance", || up.exists().then_some(()));
            child
        };
        let mut first = start();
        assert!(first.try_wait().unwrap().is_none());
        let mut second = start();
        // It listens only once the first is gone.
        assert_eq!(first.wait().unwrap().code(), Some(7));
        assert!(second.try_wait().unwrap().is_none());
        second.kill().unwrap();
        second.wait().unwrap();
        // One that was killed leaves its socket; the next is not held up by it.
        let mut third = start();
        assert!(third.try_wait().unwrap().is_none());
        third.kill().unwrap();
        third.wait().unwrap();
    }
}
