//! `stormsettings --list` (SET-122), run as a program without a display.

use std::process::Command;

#[test]
fn set_122_a_list_prints_the_pages_without_a_window() {
    let root = std::env::temp_dir().join(format!("sst-list-{}", std::process::id()));
    let page = |name: &str, manifest: &str| {
        let dir = root.join("pages").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    };
    let native = |id: &str, more: &str| {
        format!(
            "id = \"{id}\"\ntitle = \"{id}\"\nversion = \"1\"\napi-version = \"0.2\"\n\
             kind = \"native\"\nprogram = \"/bin/true\"\ngroup = \"apps\"\n{more}\n"
        )
    };
    page("a", &native("there", ""));
    page(
        "b",
        &native("absent", "[requires]\npaths = [\"/nowhere/at/all\"]"),
    );
    page("c", &native("ends", "probe = true"));
    page("d", &native("wrong", "colour = 1"));
    let run = Command::new(env!("CARGO_BIN_EXE_stormsettings"))
        .arg("--pages")
        .arg(root.join("pages"))
        .arg("--list")
        .env("HOME", &root)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .unwrap();
    let text = String::from_utf8(run.stdout).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(run.status.success(), "{text}");
    for line in ["search\tavailable", "there\tavailable", "absent\thidden"] {
        assert!(text.lines().any(|l| l == line), "{line} in:\n{text}");
    }
    assert!(text.contains("ends\tstopped: its program ended"), "{text}");
    assert!(text.lines().any(|l| l.contains("/d\trefused: ")), "{text}");
}
