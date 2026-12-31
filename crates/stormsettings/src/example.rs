//! What the tests of the host share: the example page, built as a program and as a component, and
//! directories to install it in.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::bus::Desk;
use crate::core::{Core, Places};
use crate::discover::Dirs;

/// How long a test waits for something to happen: the build machine can be busy.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// The keys of the example page, as its manifest has them.
const MANIFEST: &str = include_str!("../../../examples/page/manifest.toml");

fn build(arguments: &[&str]) -> PathBuf {
    // Beside the tests' own target directory, which this cargo's parent may hold.
    let exe = std::env::current_exe().unwrap();
    let target = exe.ancestors().nth(3).unwrap().join("example-page");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let built = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| env!("CARGO").into()))
        .args(["build", "--locked", "-p", "example-page", "--target-dir"])
        .arg(&target)
        .args(arguments)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    target
}

/// The example page as a program.
pub fn program() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| build(&["--bin", "example-page"]).join("debug/example-page"))
}

/// The example page as a component.
pub fn component() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| {
        build(&["--lib", "--release", "--target", "wasm32-wasip2"])
            .join("wasm32-wasip2/release/example_page.wasm")
    })
}

/// A directory of a test, with places for all that Settings reads and writes. Gone when dropped.
pub struct Fixture(PathBuf);

impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "sst-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(dir.join("system")).unwrap();
        std::fs::create_dir_all(dir.join("user")).unwrap();
        Self(dir)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The file with the user's values.
    pub fn values(&self) -> String {
        std::fs::read_to_string(self.path("config/stormsettings/settings.toml")).unwrap_or_default()
    }

    /// Write a page's directory.
    pub fn install(&self, directory: &str, manifest: &str, component: Option<&Path>) {
        let dir = self.path(directory);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(component) = component {
            std::fs::copy(component, dir.join("extension.wasm")).unwrap();
        }
        std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    }

    /// Install the example page as a program for the system, with `more` at the top of its manifest.
    pub fn install_program(&self, more: &str) {
        let program = format!("program = \"{}\"", program().display());
        let manifest = MANIFEST.replace("program = \"example-page\"", &program);
        self.install("system/example", &format!("{more}\n{manifest}"), None);
    }

    /// Install it as a component below `origin`, `system` or `user`.
    pub fn install_component(&self, origin: &str, more: &str) {
        let manifest = MANIFEST
            .replace("program = \"example-page\"\n", "")
            .replace("kind = \"native\"", "kind = \"settings-page\"");
        let manifest = format!("{more}\n{manifest}");
        self.install(&format!("{origin}/example"), &manifest, Some(component()));
    }

    pub fn places(&self) -> Places {
        Places {
            admin: self.path("admin"),
            desk_admin: self.path("desk-admin"),
            config: self.path("config"),
            // Nobody answers there: a test never reaches the session's own service.
            desk: Desk::peer(format!("unix:path={}", self.path("bus").display())),
        }
    }

    pub fn core(&self) -> Core {
        Core::new(
            Dirs {
                system: vec![self.path("system")],
                user: Some(self.path("user")),
            },
            self.places(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Do `step` until it gives something.
pub fn wait<T>(what: &str, mut step: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(found) = step() {
            return found;
        }
        assert!(Instant::now() < until, "waited in vain: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Write a square SVG picture of one colour.
pub fn svg(path: &Path, side: u32, colour: &str) {
    let text = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{side}" height="{side}"><rect width="{side}" height="{side}" fill="{colour}"/></svg>"#
    );
    std::fs::write(path, text).unwrap();
}

/// Write a square PNG picture of one colour.
pub fn png(path: &Path, side: u32, colour: [u8; 3]) {
    let mut png = png::Encoder::new(std::fs::File::create(path).unwrap(), side, side);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    let pixels = colour.repeat((side * side) as usize);
    let mut writer = png.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
}
