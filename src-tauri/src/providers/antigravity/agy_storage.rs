//! Which of its two places `agy` takes its login from on Linux: the Secret Service item
//! `gemini`/`antigravity`, or `antigravity-oauth-token` beside its settings in
//! `~/.gemini/antigravity-cli`.
//!
//! `agy` (1.5.29, its `compositeTokenStorage`) decides it once per run, from its own environment:
//! - the file alone when `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` is `true`, when its environment has no
//!   usable keyring (an SSH session, no D-Bus session bus, a container, WSL), or when it recorded
//!   a keyring timeout within the last hour (`cache/antigravity-keyring-unavailable`);
//! - otherwise the item first. Holding a login, the item's is used, whatever the file holds; the
//!   file's only when the item holds none, cannot be read, holds nothing `agy` could use, or does
//!   not answer within five seconds.
//!
//! OpenQuota decides it the same way from its own environment, as `agy` started from it would,
//! and writes a renewal back to the place the login was read from.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::Duration,
};

use tempfile::NamedTempFile;

use super::auth::{extract_token, SharedLogin};

/// Where `agy` takes its login from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgyStorage {
    /// The file alone: why.
    File(&'static str),
    /// The item, and the file when the item holds no login `agy` could use.
    ItemFirst,
}

/// How long `agy` waits for the item before it takes the file.
const ITEM_LIMIT: Duration = Duration::from_secs(5);
/// How long a recorded keyring timeout keeps `agy` on its file.
const MARKER_LIFETIME: Duration = Duration::from_secs(60 * 60);
const FORCE_FILE: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
/// The marker `agy` leaves after a keyring timeout, beside its settings.
const MARKER: &str = "cache/antigravity-keyring-unavailable";
/// `agy`'s login file, beside its settings.
const TOKEN_FILE: &str = "antigravity-oauth-token";

/// What `agy`'s decision reads of its environment; tests use a fake.
pub trait Environment: Send + Sync {
    /// The variable, as Go's `os.Getenv` gives it: empty when unset.
    fn var(&self, name: &str) -> String;
    fn read(&self, path: &Path) -> Option<String>;
    fn exists(&self, path: &Path) -> bool;
    fn is_socket(&self, path: &Path) -> bool;
    /// How long ago the file was last modified; zero when in the future.
    fn age(&self, path: &Path) -> Option<Duration>;
    fn uid(&self) -> u32;
}

/// `agy`'s decision; `dir` holds its settings.
pub fn decide(env: &dyn Environment, dir: &Path) -> AgyStorage {
    if env.var(FORCE_FILE).trim().eq_ignore_ascii_case("true") {
        return AgyStorage::File(FORCE_FILE);
    }
    if let Some(reason) = without_keyring(env) {
        return AgyStorage::File(reason);
    }
    if env
        .age(&dir.join(MARKER))
        .is_some_and(|age| age < MARKER_LIFETIME)
    {
        return AgyStorage::File("a recent keyring timeout");
    }
    AgyStorage::ItemFirst
}

/// Why `agy` finds no usable keyring here, if it does not.
fn without_keyring(env: &dyn Environment) -> Option<&'static str> {
    let set = |name: &str| !env.var(name).is_empty();
    let container = env.exists(Path::new("/.dockerenv"))
        || env.read(Path::new("/proc/1/cgroup")).is_some_and(|groups| {
            ["docker", "containerd", "kubepods"]
                .iter()
                .any(|name| groups.contains(name))
        });
    if container {
        return Some("a container");
    }
    let bus = env.var("DBUS_SESSION_BUS_ADDRESS");
    if matches!(bus.as_str(), "" | "none:" | "disabled:") {
        let runtime = env.var("XDG_RUNTIME_DIR");
        let socket = if runtime.is_empty() {
            PathBuf::from(format!("/run/user/{}/bus", env.uid()))
        } else {
            Path::new(&runtime).join("bus")
        };
        if !env.is_socket(&socket) {
            return Some("no D-Bus session bus");
        }
    }
    if ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION"]
        .into_iter()
        .any(set)
    {
        return Some("an SSH session");
    }
    let wsl = set("WSL_DISTRO_NAME")
        || set("WSL_INTEROP")
        || env
            .read(Path::new("/proc/sys/kernel/osrelease"))
            .is_some_and(|release| {
                let release = release.to_lowercase();
                release.contains("microsoft") || release.contains("wsl")
            });
    wsl.then_some("WSL")
}

/// `agy`'s login, read and renewed where `agy` keeps it.
pub struct AgyLogin {
    item: Arc<dyn SharedLogin>,
    dir: PathBuf,
    env: Box<dyn Environment>,
    item_limit: Duration,
}

/// Where a login was read from.
#[derive(Clone, Copy)]
pub enum Source {
    Item,
    File,
}

impl AgyLogin {
    pub fn new(
        item: Arc<dyn SharedLogin>,
        dir: PathBuf,
        env: Box<dyn Environment>,
        item_limit: Duration,
    ) -> Self {
        Self {
            item,
            dir,
            env,
            item_limit,
        }
    }

    /// The login of this user's `agy`, in this process's environment.
    #[cfg(target_os = "linux")]
    pub fn system(item: Arc<dyn SharedLogin>) -> Self {
        let dir = dirs::home_dir()
            .unwrap_or_default()
            .join(".gemini/antigravity-cli");
        Self::new(item, dir, Box::new(System), ITEM_LIMIT)
    }

    fn token_file(&self) -> PathBuf {
        self.dir.join(TOKEN_FILE)
    }

    fn read_file(&self) -> Result<Option<Vec<u8>>, String> {
        match fs::read(self.token_file()) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("The Antigravity CLI login file could not be read.".into()),
        }
    }

    /// The item, or an error when it does not answer within the limit.
    fn read_item(&self) -> Result<Option<Vec<u8>>, String> {
        let item = Arc::clone(&self.item);
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(item.read());
        });
        receiver
            .recv_timeout(self.item_limit)
            .unwrap_or_else(|_| Err("The system keyring did not answer in time.".into()))
    }
}

impl SharedLogin for AgyLogin {
    fn read(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(self.read_with_source()?.map(|(bytes, _)| bytes))
    }

    fn read_with_source(&self) -> Result<Option<(Vec<u8>, Source)>, String> {
        let with = |source| move |bytes| (bytes, source);
        if let AgyStorage::File(_) = decide(self.env.as_ref(), &self.dir) {
            return Ok(self.read_file()?.map(with(Source::File)));
        }
        let item = self.read_item();
        if let Ok(Some(raw)) = &item {
            if extract_token(raw).is_some() {
                return item.map(|raw| raw.map(with(Source::Item)));
            }
        }
        match self.read_file() {
            Ok(Some(file)) => Ok(Some((file, Source::File))),
            _ => item.map(|raw| raw.map(with(Source::Item))),
        }
    }

    // Never fall back to another store during a renewal. Also leave a newer
    // login alone if the original store changed since validation.
    fn write(&self, source: Source, original: &[u8], value: &[u8]) -> Result<(), String> {
        let current = match source {
            Source::Item => self.read_item()?,
            Source::File => self.read_file()?,
        };
        if current.as_deref() != Some(original) {
            return Err("The Antigravity CLI login changed during renewal.".into());
        }
        match source {
            Source::Item => self.item.write(source, original, value),
            Source::File => write_private(&self.token_file(), value)
                .map_err(|_| "The Antigravity CLI login file could not be updated.".into()),
        }
    }
}

/// Replaces the file with `bytes`, readable by its owner alone, as `agy` writes it.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// This process's environment.
#[cfg(target_os = "linux")]
struct System;

#[cfg(target_os = "linux")]
impl Environment for System {
    fn var(&self, name: &str) -> String {
        std::env::var(name).unwrap_or_default()
    }

    fn read(&self, path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    fn exists(&self, path: &Path) -> bool {
        fs::metadata(path).is_ok()
    }

    fn is_socket(&self, path: &Path) -> bool {
        use std::os::unix::fs::FileTypeExt;
        fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
    }

    fn age(&self, path: &Path) -> Option<Duration> {
        let modified = fs::metadata(path).ok()?.modified().ok()?;
        Some(modified.elapsed().unwrap_or_default())
    }

    fn uid(&self) -> u32 {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Mutex};

    use tempfile::tempdir;

    use super::*;

    /// An environment in memory: a desktop session with its bus, unless told otherwise.
    struct Fake {
        vars: HashMap<&'static str, &'static str>,
        files: HashMap<PathBuf, String>,
        sockets: Vec<PathBuf>,
        ages: HashMap<PathBuf, Duration>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                vars: HashMap::from([("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")]),
                files: HashMap::new(),
                sockets: vec![],
                ages: HashMap::new(),
            }
        }
    }

    impl Environment for Fake {
        fn var(&self, name: &str) -> String {
            self.vars.get(name).copied().unwrap_or_default().to_owned()
        }

        fn read(&self, path: &Path) -> Option<String> {
            self.files.get(path).cloned()
        }

        fn exists(&self, path: &Path) -> bool {
            self.files.contains_key(path)
        }

        fn is_socket(&self, path: &Path) -> bool {
            self.sockets.iter().any(|socket| socket == path)
        }

        fn age(&self, path: &Path) -> Option<Duration> {
            self.ages.get(path).copied()
        }

        fn uid(&self) -> u32 {
            1000
        }
    }

    fn dir() -> &'static Path {
        Path::new("/home/u/.gemini/antigravity-cli")
    }

    #[test]
    fn a_desktop_session_takes_the_item_first() {
        assert_eq!(decide(&Fake::default(), dir()), AgyStorage::ItemFirst);
    }

    #[test]
    fn agy_keeps_to_its_file_where_it_finds_no_usable_keyring() {
        let with = |name, value| {
            let mut env = Fake::default();
            env.vars.insert(name, value);
            decide(&env, dir())
        };
        for name in ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION"] {
            assert_eq!(
                with(name, "10.0.0.2 5000 22"),
                AgyStorage::File("an SSH session")
            );
        }
        for name in ["WSL_DISTRO_NAME", "WSL_INTEROP"] {
            assert_eq!(with(name, "Ubuntu"), AgyStorage::File("WSL"));
        }
        assert_eq!(with(FORCE_FILE, " TRUE "), AgyStorage::File(FORCE_FILE));
        assert_eq!(with(FORCE_FILE, "1"), AgyStorage::ItemFirst);

        let mut env = Fake::default();
        env.files.insert("/.dockerenv".into(), String::new());
        assert_eq!(decide(&env, dir()), AgyStorage::File("a container"));
        let mut env = Fake::default();
        env.files.insert(
            "/proc/1/cgroup".into(),
            "0::/kubepods/besteffort/pod1".into(),
        );
        assert_eq!(decide(&env, dir()), AgyStorage::File("a container"));
        env.files
            .insert("/proc/1/cgroup".into(), "0::/init.scope".into());
        assert_eq!(decide(&env, dir()), AgyStorage::ItemFirst);
        let mut env = Fake::default();
        env.files.insert(
            "/proc/sys/kernel/osrelease".into(),
            "5.15.153.1-Microsoft-standard-WSL2".into(),
        );
        assert_eq!(decide(&env, dir()), AgyStorage::File("WSL"));
    }

    #[test]
    fn without_a_bus_address_the_default_bus_decides() {
        for address in ["", "none:", "disabled:"] {
            let mut env = Fake::default();
            env.vars.insert("DBUS_SESSION_BUS_ADDRESS", address);
            assert_eq!(
                decide(&env, dir()),
                AgyStorage::File("no D-Bus session bus")
            );
            env.sockets.push("/run/user/1000/bus".into());
            assert_eq!(decide(&env, dir()), AgyStorage::ItemFirst);
            env.vars.insert("XDG_RUNTIME_DIR", "/tmp/runtime");
            assert_eq!(
                decide(&env, dir()),
                AgyStorage::File("no D-Bus session bus")
            );
            env.sockets.push("/tmp/runtime/bus".into());
            assert_eq!(decide(&env, dir()), AgyStorage::ItemFirst);
        }
    }

    #[test]
    fn a_keyring_timeout_keeps_agy_on_its_file_for_an_hour() {
        let marker = dir().join(MARKER);
        let mut env = Fake::default();
        env.ages.insert(marker.clone(), Duration::from_secs(3599));
        assert_eq!(
            decide(&env, dir()),
            AgyStorage::File("a recent keyring timeout")
        );
        env.ages.insert(marker, MARKER_LIFETIME);
        assert_eq!(decide(&env, dir()), AgyStorage::ItemFirst);
    }

    /// The Secret Service item in memory.
    #[derive(Default)]
    struct Item {
        value: Mutex<Option<Vec<u8>>>,
        reads: Mutex<usize>,
        delay: Duration,
    }

    impl SharedLogin for Item {
        fn read(&self) -> Result<Option<Vec<u8>>, String> {
            *self.reads.lock().unwrap() += 1;
            std::thread::sleep(self.delay);
            Ok(self.value.lock().unwrap().clone())
        }

        fn write(&self, _: Source, _: &[u8], value: &[u8]) -> Result<(), String> {
            *self.value.lock().unwrap() = Some(value.to_vec());
            Ok(())
        }
    }

    fn login(access: &str) -> Vec<u8> {
        format!(r#"{{"token":{{"access_token":"{access}","refresh_token":"r"}}}}"#).into_bytes()
    }

    fn agy(item: &Arc<Item>, dir: &Path, env: Fake) -> AgyLogin {
        AgyLogin::new(
            item.clone(),
            dir.to_path_buf(),
            Box::new(env),
            Duration::from_millis(200),
        )
    }

    #[test]
    fn the_items_login_is_taken_first_and_the_file_only_without_one() {
        let home = tempdir().unwrap();
        let file = home.path().join(TOKEN_FILE);
        let item = Arc::new(Item::default());
        let login_of = |item: &Arc<Item>| agy(item, home.path(), Fake::default()).read();
        assert_eq!(login_of(&item), Ok(None));

        fs::write(&file, login("in-file")).unwrap();
        assert_eq!(login_of(&item), Ok(Some(login("in-file"))));
        // A login in the item is taken, whatever the file holds.
        *item.value.lock().unwrap() = Some(login("in-item"));
        assert_eq!(login_of(&item), Ok(Some(login("in-item"))));
        // Nothing agy could use in the item: the file's.
        *item.value.lock().unwrap() = Some(b"{}".to_vec());
        assert_eq!(login_of(&item), Ok(Some(login("in-file"))));

        // A renewal goes back where the login was read from.
        let shared = agy(&item, home.path(), Fake::default());
        shared
            .write(Source::File, &login("in-file"), &login("renewed-file"))
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), login("renewed-file"));
        *item.value.lock().unwrap() = Some(login("in-item"));
        shared
            .write(Source::Item, &login("in-item"), &login("renewed-item"))
            .unwrap();
        assert_eq!(
            item.value.lock().unwrap().clone(),
            Some(login("renewed-item"))
        );
        assert_eq!(fs::read(&file).unwrap(), login("renewed-file"));
    }

    #[test]
    fn an_item_that_does_not_answer_in_time_gives_way_to_the_file() {
        let home = tempdir().unwrap();
        fs::write(home.path().join(TOKEN_FILE), login("in-file")).unwrap();
        let item = Arc::new(Item {
            value: Mutex::new(Some(login("in-item"))),
            delay: Duration::from_millis(400),
            ..Default::default()
        });
        assert_eq!(
            agy(&item, home.path(), Fake::default()).read(),
            Ok(Some(login("in-file")))
        );
    }

    #[test]
    fn where_agy_keeps_to_its_file_the_item_is_left_alone() {
        let home = tempdir().unwrap();
        let file = home.path().join(TOKEN_FILE);
        let item = Arc::new(Item {
            value: Mutex::new(Some(login("in-item"))),
            ..Default::default()
        });
        let mut env = Fake::default();
        env.vars
            .insert("SSH_CONNECTION", "10.0.0.2 5000 10.0.0.1 22");
        let shared = agy(&item, home.path(), env);
        assert_eq!(shared.read(), Ok(None));
        assert!(shared
            .write(Source::File, &login("in-file"), &login("renewed"))
            .is_err());

        fs::write(&file, login("in-file")).unwrap();
        assert_eq!(shared.read(), Ok(Some(login("in-file"))));
        shared
            .write(Source::File, &login("in-file"), &login("renewed"))
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), login("renewed"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(*item.reads.lock().unwrap(), 0);
        assert_eq!(item.value.lock().unwrap().clone(), Some(login("in-item")));
    }

    #[test]
    fn renewal_leaves_a_replaced_file_and_a_recovered_keyring_alone() {
        let home = tempdir().unwrap();
        let file = home.path().join(TOKEN_FILE);
        fs::write(&file, login("old")).unwrap();
        let item = Arc::new(Item::default());
        let shared = agy(&item, home.path(), Fake::default());
        let (original, source) = shared.read_with_source().unwrap().unwrap();
        *item.value.lock().unwrap() = Some(login("other"));
        fs::write(&file, login("newer")).unwrap();
        assert!(shared.write(source, &original, &login("renewed")).is_err());
        assert_eq!(fs::read(&file).unwrap(), login("newer"));
        assert_eq!(*item.value.lock().unwrap(), Some(login("other")));
    }

    #[test]
    fn renewal_must_not_switch_stores() {
        use std::sync::atomic::{AtomicBool, Ordering};
        #[derive(Default)]
        struct Flaky {
            seen: AtomicBool,
        }
        impl SharedLogin for Flaky {
            fn read(&self) -> Result<Option<Vec<u8>>, String> {
                if !self.seen.swap(true, Ordering::Relaxed) {
                    Ok(Some(login("from-item")))
                } else {
                    Err("unavailable".into())
                }
            }
            fn write(&self, _: Source, _: &[u8], _: &[u8]) -> Result<(), String> {
                Err("unavailable".into())
            }
        }
        let dir = tempdir().unwrap();
        let path = dir.path().join(TOKEN_FILE);
        let before = br#"{"token":{"access_token":"other","refresh_token":"other-refresh"}}"#;
        fs::write(&path, before).unwrap();
        let shared = AgyLogin::new(
            Arc::new(Flaky::default()),
            dir.path().to_owned(),
            Box::new(Fake::default()),
            Duration::from_secs(1),
        );
        super::super::auth::write_back_renewal(&shared, "r", "renewed", 3600.0, chrono::Utc::now());
        assert!(
            fs::read(path).unwrap() == before,
            "renewal of the item overwrote a different file login"
        );
    }
}
