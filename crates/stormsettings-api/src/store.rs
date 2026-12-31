//! The settings files (SET-113, SET-114): the administrator's values and locks, and the user's
//! values. Settings writes them; a service that owns a page can read its settings with [`Store`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::{Key, Value};

/// The administrator's files.
pub const ADMIN_DIR: &str = "/etc/stormsettings/settings.d";

/// The user's file, below the configuration directory (`$XDG_CONFIG_HOME`).
pub const USER_FILE: &str = "stormsettings/settings.toml";

/// Why a setting is not stored.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the administrator has locked it")]
    Locked,
    #[error("{0} is not one of its values")]
    Value(Value),
    #[error("{0}: {1}")]
    File(PathBuf, String),
}

/// What the administrator set for all users.
#[derive(Debug, Clone, Default)]
pub struct Admin {
    values: BTreeMap<String, toml::Value>,
    locked: BTreeSet<String>,
    /// A file that could not be used, and why: everything is locked then.
    broken: Option<String>,
}

impl Admin {
    /// Read `dir`'s `*.toml` in the order of their names; a later one wins. No directory is no files.
    pub fn load(dir: &Path) -> Self {
        let mut admin = Self::default();
        if let Err(why) = admin.read(dir) {
            admin.broken = Some(why);
        }
        admin
    }

    fn read(&mut self, dir: &Path) -> Result<(), String> {
        let failed = |path: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(failed(dir, &e)),
        };
        let mut files = Vec::new();
        for entry in entries {
            let path = entry.map_err(|e| failed(dir, &e))?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                files.push(path);
            }
        }
        files.sort();
        for path in files {
            let text = std::fs::read_to_string(&path).map_err(|e| failed(&path, &e))?;
            let mut table: toml::Table = text.parse().map_err(|e| failed(&path, &e))?;
            match table.remove("locked") {
                None => {}
                Some(toml::Value::Array(keys)) => {
                    for key in keys {
                        let toml::Value::String(key) = key else {
                            return Err(failed(&path, &"`locked` has something not a key"));
                        };
                        self.locked.insert(key);
                    }
                }
                Some(_) => return Err(failed(&path, &"`locked` is not an array of keys")),
            }
            flatten("", table, &mut self.values);
        }
        Ok(())
    }

    pub fn locks(&self, key: &str) -> bool {
        self.broken.is_some() || self.locked.contains(key)
    }

    /// The file that could not be used, and why.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }
}

/// `[wifi] auto-join = true` is `wifi.auto-join`.
fn flatten(prefix: &str, table: toml::Table, out: &mut BTreeMap<String, toml::Value>) {
    for (name, value) in table {
        let id = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}.{name}")
        };
        match value {
            toml::Value::Table(inner) => flatten(&id, inner, out),
            value => {
                out.insert(id, value);
            }
        }
    }
}

/// `value`, where `key` can have it.
fn typed(key: &Key, value: &toml::Value) -> Option<Value> {
    let value = match value {
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Integer(i) => Value::Int(*i),
        toml::Value::String(s) => Value::Str(s.clone()),
        _ => return None,
    };
    key.accepts(&value).then_some(value)
}

fn untyped(value: &Value) -> toml::Value {
    match value {
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Int(i) => toml::Value::Integer(*i),
        Value::Str(s) => toml::Value::String(s.clone()),
    }
}

/// The settings of one user.
#[derive(Debug, Clone)]
pub struct Store {
    admin: Admin,
    user: BTreeMap<String, toml::Value>,
    file: PathBuf,
}

impl Store {
    /// The settings in `admin_dir` ([`ADMIN_DIR`]) and `file` ([`USER_FILE`]). A user's file that
    /// cannot be parsed is not used, and is moved aside before another is written.
    pub fn open(admin_dir: &Path, file: PathBuf) -> Self {
        let user = read_user(&file).unwrap_or_default();
        Self {
            admin: Admin::load(admin_dir),
            user,
            file,
        }
    }

    pub fn admin(&self) -> &Admin {
        &self.admin
    }

    /// The value in use. One in a file that the key cannot have counts as not there.
    pub fn get(&self, key: &Key) -> Value {
        let of = |values: &BTreeMap<String, toml::Value>| {
            values.get(&key.id).and_then(|v| typed(key, v))
        };
        let user = if self.admin.locks(&key.id) {
            None
        } else {
            of(&self.user)
        };
        user.or_else(|| of(&self.admin.values))
            .unwrap_or_else(|| key.default.clone())
    }

    pub fn locked(&self, key: &str) -> bool {
        self.admin.locks(key)
    }

    /// Store a value: it is in the file when this returns, or nothing has changed.
    pub fn set(&mut self, key: &Key, value: &Value) -> Result<(), StoreError> {
        if self.locked(&key.id) {
            return Err(StoreError::Locked);
        }
        if !key.accepts(value) {
            return Err(StoreError::Value(value.clone()));
        }
        let failed = |e: String| StoreError::File(self.file.clone(), e);
        // What was written there meanwhile stays.
        let mut user = match read_user(&self.file) {
            Ok(user) => user,
            Err(why) => {
                move_aside(&self.file).map_err(|e| failed(format!("{why}; {e}")))?;
                BTreeMap::new()
            }
        };
        user.insert(key.id.clone(), untyped(value));
        write_atomic(&self.file, &to_toml(&user)).map_err(|e| failed(e.to_string()))?;
        self.user = user;
        Ok(())
    }
}

fn read_user(file: &Path) -> Result<BTreeMap<String, toml::Value>, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e.to_string()),
    };
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let mut values = BTreeMap::new();
    flatten("", table, &mut values);
    Ok(values)
}

/// One `a.b = value` a line. Names that are not bare are quoted.
fn to_toml(values: &BTreeMap<String, toml::Value>) -> String {
    let bare = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let mut text = String::new();
    for (id, value) in values {
        let name: Vec<String> = id
            .split('.')
            .map(|part| {
                if bare(part) {
                    part.to_owned()
                } else {
                    toml::Value::String(part.to_owned()).to_string()
                }
            })
            .collect();
        text.push_str(&format!("{} = {value}\n", name.join(".")));
    }
    text
}

fn move_aside(file: &Path) -> std::io::Result<()> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut to = file.as_os_str().to_owned();
    to.push(format!(".rejected-{seconds}"));
    std::fs::rename(file, to)
}

/// Replace `path` so that a reader finds the old text or the new one, also after a crash.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("it has no directory"))?;
    std::fs::create_dir_all(dir)?;
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}", std::process::id()));
    let new = dir.join(name);
    let written = (|| {
        let mut file = std::fs::File::create(&new)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&new, path)?;
        std::fs::File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    fn key(id: &str) -> Key {
        Key {
            id: id.into(),
            kind: Kind::Int {
                min: 0,
                max: 9,
                step: 1,
            },
            default: 1i64.into(),
            description: "d".into(),
        }
    }

    struct Dirs(PathBuf);

    impl Dirs {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("store-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("admin")).unwrap();
            Self(dir)
        }
        fn admin(&self, name: &str, text: &str) {
            std::fs::write(self.0.join("admin").join(name), text).unwrap();
        }
        fn file(&self) -> PathBuf {
            self.0.join("user/settings.toml")
        }
        fn open(&self) -> Store {
            Store::open(&self.0.join("admin"), self.file())
        }
    }

    impl Drop for Dirs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn set_113_a_default_then_administrator_then_user() {
        let dirs = Dirs::new("layers");
        assert_eq!(dirs.open().get(&key("a.b")), 1i64.into());
        dirs.admin("10.toml", "[a]\nb = 2\n");
        dirs.admin("20.toml", "a.b = 3\n");
        assert_eq!(dirs.open().get(&key("a.b")), 3i64.into());
        let mut store = dirs.open();
        store.set(&key("a.b"), &4i64.into()).unwrap();
        assert_eq!(store.get(&key("a.b")), 4i64.into());
        assert_eq!(dirs.open().get(&key("a.b")), 4i64.into());
        assert!(matches!(
            store.set(&key("a.b"), &99i64.into()),
            Err(StoreError::Value(_))
        ));
        // Nothing but the file is left in the directory.
        let left = std::fs::read_dir(dirs.0.join("user")).unwrap().count();
        assert_eq!(left, 1);
    }

    #[test]
    fn set_113_a_values_of_other_pages_stay() {
        let dirs = Dirs::new("others");
        std::fs::create_dir_all(dirs.0.join("user")).unwrap();
        std::fs::write(
            dirs.file(),
            "gone.page = \"x\"\na.\"odd name\" = [1]\na.b = 77\n",
        )
        .unwrap();
        let mut store = dirs.open();
        // Not a value the key can have.
        assert_eq!(store.get(&key("a.b")), 1i64.into());
        store.set(&key("a.c"), &5i64.into()).unwrap();
        let text = std::fs::read_to_string(dirs.file()).unwrap();
        assert!(
            text.contains("gone.page = \"x\"") && text.contains("odd name"),
            "{text}"
        );
        assert_eq!(dirs.open().get(&key("a.c")), 5i64.into());
    }

    #[test]
    fn set_113_a_a_failed_write_changes_nothing() {
        let dirs = Dirs::new("fails");
        std::fs::write(dirs.0.join("user"), "a file").unwrap();
        let mut store = dirs.open();
        let failed = store.set(&key("a.b"), &5i64.into());
        assert!(matches!(failed, Err(StoreError::File(..))), "{failed:?}");
        assert_eq!(store.get(&key("a.b")), 1i64.into());
    }

    #[test]
    fn set_113_a_a_broken_user_file_is_kept_aside() {
        let dirs = Dirs::new("broken-user");
        std::fs::create_dir_all(dirs.0.join("user")).unwrap();
        std::fs::write(dirs.file(), "a.b = \n").unwrap();
        let mut store = dirs.open();
        store.set(&key("a.b"), &5i64.into()).unwrap();
        let aside = std::fs::read_dir(dirs.0.join("user"))
            .unwrap()
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().contains(".rejected-"))
            .unwrap();
        assert_eq!(std::fs::read_to_string(aside.path()).unwrap(), "a.b = \n");
    }

    #[test]
    fn set_114_a_locks() {
        let dirs = Dirs::new("locks");
        dirs.open().set(&key("a.b"), &5i64.into()).unwrap();
        dirs.admin(
            "lock.toml",
            "locked = [\"a.b\", \"not.installed\"]\na.b = 2\n",
        );
        let mut store = dirs.open();
        assert!(store.locked("a.b") && !store.locked("a.c"));
        assert_eq!(store.get(&key("a.b")), 2i64.into());
        assert!(matches!(
            store.set(&key("a.b"), &3i64.into()),
            Err(StoreError::Locked)
        ));
    }

    #[test]
    fn set_114_a_a_broken_administrator_file_locks_all() {
        for text in ["locked = \"a.b\"\n", "locked = [1]\n", "a.b = \n"] {
            let dirs = Dirs::new("broken-admin");
            dirs.admin("bad.toml", text);
            let mut store = dirs.open();
            assert!(store.admin().broken().unwrap().contains("bad.toml"));
            assert!(store.locked("a.b") && store.set(&key("a.b"), &3i64.into()).is_err());
        }
    }
}
