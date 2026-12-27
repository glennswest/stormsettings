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
