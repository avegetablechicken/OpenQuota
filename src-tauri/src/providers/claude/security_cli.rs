//! Claude Code's macOS login, kept through `/usr/bin/security` exactly as the CLI keeps it.
//!
//! Claude Code writes `Claude Code-credentials` with that tool, so the item's partition list is
//! `apple-tool:`. An in-process read or write runs as OpenQuota (`teamid:…`) and does not match.
//! The read is refused, and a write would replace the partition list with OpenQuota's, after which
//! Claude Code would have to be authorized again. Going through the same tool keeps `apple-tool:`
//! for both. The tool cannot be told to fail rather than prompt, so every invocation has a deadline.
//! `security -i` also has a fixed line buffer, so an update that would not fit is refused before
//! the tool is started.

use std::{io, time::Duration};

use zeroize::Zeroizing;

/// How long one `security` invocation may wait, typically on a Keychain prompt.
const SECURITY_TIMEOUT: Duration = Duration::from_secs(60);
/// `security`'s exit status for errSecItemNotFound.
const ITEM_NOT_FOUND_EXIT: i32 = 44;
/// Low 8 bits of errSecInteractionNotAllowed (-25308). The tool exits with this when a locked
/// login keychain, or an item that still needs Allow, cannot present its dialog.
const INTERACTION_NOT_ALLOWED_EXIT: i32 = 36;
/// `security -i` reads one command per line into a buffer of this size.
const INTERACTIVE_LINE_LIMIT: usize = 4096;

pub struct CommandOutput {
    /// The exit status; `None` once the tool was ended by a signal.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
}

/// Runs `/usr/bin/security`; tests substitute a fake.
pub trait SecurityRunner: Send + Sync {
    /// Runs the tool with `args`, writing `input` to its standard input when given, and gives up
    /// (ending the tool) after `timeout`.
    fn run(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        timeout: Duration,
    ) -> io::Result<CommandOutput>;
}

#[cfg(target_os = "macos")]
pub struct SystemSecurity;

#[cfg(target_os = "macos")]
impl SecurityRunner for SystemSecurity {
    fn run(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        timeout: Duration,
    ) -> io::Result<CommandOutput> {
        let output = crate::child_process::output_with_input_and_timeout(
            crate::child_process::background_command("/usr/bin/security").args(args),
            input,
            timeout,
        )?;
        let status = output.status.code();
        if status != Some(0) {
            let detail = String::from_utf8_lossy(&output.stderr);
            let detail = detail
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("")
                .chars()
                .take(180)
                .collect::<String>();
            crate::app_info!(
                "auth:claude",
                "security exited {status:?}: {detail} ({})",
                args.join(" ")
            );
        }
        Ok(CommandOutput {
            status,
            stdout: output.stdout,
        })
    }
}

/// The generic password for `service` and `account`; `None` when there is no such item.
pub fn read(
    runner: &dyn SecurityRunner,
    service: &str,
    account: &str,
) -> Result<Option<Vec<u8>>, String> {
    read_in(runner, service, account, None)
}

fn read_in(
    runner: &dyn SecurityRunner,
    service: &str,
    account: &str,
    keychain: Option<&str>,
) -> Result<Option<Vec<u8>>, String> {
    let mut args = vec!["find-generic-password", "-s", service, "-a", account, "-w"];
    if let Some(path) = keychain {
        args.push(path);
    }
    let output = runner
        .run(&args, None, SECURITY_TIMEOUT)
        .map_err(|_| "The macOS Keychain could not be read in time.".to_owned())?;
    match output.status {
        Some(0) => Ok(Some(password_from_output(output.stdout))),
        Some(ITEM_NOT_FOUND_EXIT) => Ok(None),
        Some(INTERACTION_NOT_ALLOWED_EXIT) => Err(interaction_not_allowed()),
        _ => Err("The macOS Keychain could not be read.".into()),
    }
}

/// Replaces the generic password for `service` and `account` with `value`, then rereads it.
/// `security -i` does not document whether a failed command changes its exit status.
pub fn write(
    runner: &dyn SecurityRunner,
    service: &str,
    account: &str,
    value: &[u8],
) -> Result<(), String> {
    let command = add_command(service, account, value)?;
    let output = runner
        .run(&["-i"], Some(command.as_bytes()), SECURITY_TIMEOUT)
        .map_err(|_| "The macOS Keychain could not be updated in time.".to_owned())?;
    if output.status == Some(INTERACTION_NOT_ALLOWED_EXIT) {
        return Err(interaction_not_allowed());
    }
    if output.status != Some(0) {
        return Err("The macOS Keychain could not be updated.".into());
    }
    match read(runner, service, account)? {
        Some(saved) if saved == value => Ok(()),
        _ => Err("The macOS Keychain item was not updated.".into()),
    }
}

#[cfg(target_os = "macos")]
pub fn read_item(service: &str, account: &str) -> Result<Option<Vec<u8>>, String> {
    let found = read(&SystemSecurity, service, account);
    if !matches!(found, Ok(None)) {
        return found;
    }
    // A menu-bar process can have no keychain search list. The login keychain file still holds
    // the item; naming it makes the search valid.
    let Some(path) = login_keychain_path() else {
        return found;
    };
    read_in(&SystemSecurity, service, account, Some(&path))
}

#[cfg(target_os = "macos")]
fn login_keychain_path() -> Option<String> {
    let home = std::env::var_os("HOME")?;
    let path = std::path::PathBuf::from(home).join("Library/Keychains/login.keychain-db");
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
pub fn write_item(service: &str, account: &str, value: &[u8]) -> Result<(), String> {
    write(&SystemSecurity, service, account, value)
}

/// The account named on the `service` item. This lookup does not read the password.
#[cfg(target_os = "macos")]
pub fn find_account(service: &str) -> Result<Option<String>, String> {
    let found = account_in(&SystemSecurity, service, None);
    if !matches!(found, Ok(None)) {
        return found;
    }
    let Some(path) = login_keychain_path() else {
        return found;
    };
    account_in(&SystemSecurity, service, Some(&path))
}

#[cfg(target_os = "macos")]
fn account_in(
    runner: &dyn SecurityRunner,
    service: &str,
    keychain: Option<&str>,
) -> Result<Option<String>, String> {
    let mut args = vec!["find-generic-password", "-s", service];
    if let Some(path) = keychain {
        args.push(path);
    }
    let output = runner
        .run(&args, None, SECURITY_TIMEOUT)
        .map_err(|_| "The macOS Keychain could not be read in time.".to_owned())?;
    match output.status {
        Some(0) => Ok(account_attribute(&output.stdout)),
        Some(ITEM_NOT_FOUND_EXIT) => Ok(None),
        Some(INTERACTION_NOT_ALLOWED_EXIT) => Err(interaction_not_allowed()),
        _ => Err("The macOS Keychain could not be read.".into()),
    }
}

/// `security find-generic-password` prints `"acct"<blob>="name"` and does not print the password
/// unless `-g` or `-w` is passed. Neither is passed here.
fn account_attribute(stdout: &[u8]) -> Option<String> {
    const MARKER: &[u8] = b"\"acct\"<blob>=";
    let start = stdout
        .windows(MARKER.len())
        .position(|window| window == MARKER)?
        + MARKER.len();
    let rest = stdout[start..]
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|index| &stdout[start + index..])?;
    if rest.first() != Some(&b'"') {
        return None;
    }
    let mut account = Vec::new();
    let mut bytes = rest[1..].iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'\\' {
            account.push(bytes.next()?);
            continue;
        }
        if byte == b'"' {
            let account = String::from_utf8(account).ok()?;
            let account = account.trim();
            return (!account.is_empty()).then(|| account.to_owned());
        }
        account.push(byte);
    }
    None
}

fn interaction_not_allowed() -> String {
    "The macOS Keychain could not be used because user interaction is not allowed.".to_owned()
}

/// The interactive command saving `value`. The secret is hexadecimal on standard input, never on
/// the command line. Service and account are quoted because Claude Code's service name contains
/// spaces and `security -i` splits its line on whitespace.
fn add_command(service: &str, account: &str, value: &[u8]) -> Result<Zeroizing<String>, String> {
    let command = Zeroizing::new(format!(
        "add-generic-password -U -s {} -a {} -X {}\n",
        quote_arg(service),
        quote_arg(account),
        hex(value).as_str()
    ));
    if command.len() > INTERACTIVE_LINE_LIMIT {
        return Err("The credential is too large for the macOS Keychain tool.".into());
    }
    Ok(command)
}

fn quote_arg(value: &str) -> String {
    let mut quoted = String::from("\"");
    for character in value.chars() {
        if character == '\\' || character == '"' {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

/// `security -w` prints a password followed by a newline, in hexadecimal when it holds a byte
/// that is not printable ASCII. Hexadecimal output is decoded only when the bytes it stands for
/// could not have been printed as they are. A printable password made only of hexadecimal digits
/// stays as stored: Claude Code's hex-encoded credential document is one of those.
fn password_from_output(mut stdout: Vec<u8>) -> Vec<u8> {
    if stdout.last() == Some(&b'\n') {
        stdout.pop();
    }
    match unhex(&stdout) {
        Some(bytes) if bytes.iter().any(|byte| !(0x20..=0x7e).contains(byte)) => bytes,
        _ => stdout,
    }
}

fn hex(bytes: &[u8]) -> Zeroizing<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for &byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return None;
    }
    text.chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{io, sync::Mutex, time::Duration};

    use super::{
        read, unhex, write, CommandOutput, SecurityRunner, INTERACTIVE_LINE_LIMIT, SECURITY_TIMEOUT,
    };

    /// One invocation: its arguments, its standard input and its deadline.
    type Call = (Vec<String>, Option<String>, Duration);

    /// A stand-in for `/usr/bin/security` over one in-memory item. It records every call and
    /// answers as the tool does: `-w` output in hexadecimal for unprintable bytes, exit 44 when
    /// there is no item.
    #[derive(Default)]
    struct FakeSecurity {
        service: String,
        account: String,
        item: Mutex<Option<Vec<u8>>>,
        calls: Mutex<Vec<Call>>,
        timed_out: bool,
        ignore_writes: bool,
        status: Option<i32>,
    }

    impl FakeSecurity {
        fn holding(service: &str, account: &str, item: &[u8]) -> Self {
            Self {
                service: service.to_owned(),
                account: account.to_owned(),
                item: Mutex::new(Some(item.to_vec())),
                ..Self::default()
            }
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SecurityRunner for FakeSecurity {
        fn run(
            &self,
            args: &[&str],
            input: Option<&[u8]>,
            timeout: Duration,
        ) -> io::Result<CommandOutput> {
            let input = input.map(|input| String::from_utf8(input.to_vec()).unwrap());
            self.calls.lock().unwrap().push((
                args.iter().map(|arg| (*arg).to_owned()).collect(),
                input.clone(),
                timeout,
            ));
            if self.timed_out {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
            }
            if let Some(status) = self.status {
                return Ok(CommandOutput {
                    status: Some(status),
                    stdout: Vec::new(),
                });
            }
            let mut item = self.item.lock().unwrap();
            if args == ["-i"] {
                let command = input.unwrap();
                let value = stored_bytes(&self.service, &self.account, &command);
                if !self.ignore_writes {
                    *item = Some(value);
                }
                return Ok(CommandOutput {
                    status: Some(0),
                    stdout: Vec::new(),
                });
            }
            assert_eq!(
                args,
                [
                    "find-generic-password",
                    "-s",
                    &self.service,
                    "-a",
                    &self.account,
                    "-w"
                ]
            );
            Ok(match item.as_ref() {
                Some(value) => {
                    let mut stdout = if value.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
                        value.clone()
                    } else {
                        value
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>()
                            .into_bytes()
                    };
                    stdout.push(b'\n');
                    CommandOutput {
                        status: Some(0),
                        stdout,
                    }
                }
                None => CommandOutput {
                    status: Some(44),
                    stdout: Vec::new(),
                },
            })
        }
    }

    fn stored_bytes(service: &str, account: &str, command: &str) -> Vec<u8> {
        let args = unquote_command(command);
        assert_eq!(
            &args[..args.len() - 1],
            [
                "add-generic-password".to_owned(),
                "-U".to_owned(),
                "-s".to_owned(),
                service.to_owned(),
                "-a".to_owned(),
                account.to_owned(),
                "-X".to_owned(),
            ]
        );
        let encoded = args.last().unwrap();
        assert!(encoded.bytes().all(|byte| byte.is_ascii_hexdigit()));
        unhex(encoded.as_bytes()).unwrap()
    }

    fn unquote_command(command: &str) -> Vec<String> {
        let mut args = Vec::new();
        let mut current = String::new();
        let mut characters = command.trim_end_matches('\n').chars().peekable();
        let mut quoted = false;
        while let Some(character) = characters.next() {
            match character {
                '\\' if quoted => {
                    current.push(characters.next().unwrap());
                }
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => {
                    if !current.is_empty() {
                        args.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(character),
            }
        }
        if !current.is_empty() {
            args.push(current);
        }
        args
    }

    fn read_call(service: &str, account: &str) -> Vec<String> {
        ["find-generic-password", "-s", service, "-a", account, "-w"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn account_attribute_is_the_quoted_acct_and_not_the_password() {
        let sample = br#"
keychain: "/Users/example/Library/Keychains/login.keychain-db"
class: "genp"
attributes:
    "acct"<blob>="ya\"tm"
    "svce"<blob>="Claude Code-credentials"
"#;
        assert_eq!(super::account_attribute(sample).as_deref(), Some("ya\"tm"));
        assert!(super::account_attribute(b"\"svce\"<blob>=\"only-the-service\"").is_none());
    }

    #[test]
    fn reads_the_named_item_and_maps_a_missing_item_to_none() {
        let security = FakeSecurity::holding("Claude Code-credentials", "yatm", b"{\"a\":1}");
        assert_eq!(
            read(&security, "Claude Code-credentials", "yatm")
                .unwrap()
                .as_deref(),
            Some(b"{\"a\":1}".as_slice())
        );
        assert_eq!(
            security.calls(),
            [(
                read_call("Claude Code-credentials", "yatm"),
                None,
                SECURITY_TIMEOUT
            )]
        );

        let missing = FakeSecurity {
            service: "Claude Code-credentials".into(),
            account: "yatm".into(),
            ..FakeSecurity::default()
        };
        assert!(read(&missing, "Claude Code-credentials", "yatm")
            .unwrap()
            .is_none());
    }

    #[test]
    fn hexadecimal_output_is_decoded_only_for_unprintable_passwords() {
        let unprintable = "{\"email\":\"usér@example.com\"}".as_bytes();
        let security = FakeSecurity::holding("Claude Code-credentials", "", unprintable);
        assert_eq!(
            read(&security, "Claude Code-credentials", "")
                .unwrap()
                .as_deref(),
            Some(unprintable)
        );
        // Digits standing for printable bytes cannot be `security`'s hexadecimal form.
        let digits = FakeSecurity::holding("Claude Code-credentials", "yatm", b"4142");
        assert_eq!(
            read(&digits, "Claude Code-credentials", "yatm")
                .unwrap()
                .as_deref(),
            Some(b"4142".as_slice())
        );
    }

    #[test]
    fn a_timeout_or_unexpected_status_is_an_error() {
        let timed_out = FakeSecurity {
            timed_out: true,
            ..FakeSecurity::default()
        };
        assert!(read(&timed_out, "Claude Code-credentials", "yatm").is_err());

        let denied = FakeSecurity {
            status: Some(1),
            ..FakeSecurity::default()
        };
        assert!(read(&denied, "Claude Code-credentials", "yatm").is_err());

        let no_dialog = FakeSecurity {
            status: Some(36),
            ..FakeSecurity::default()
        };
        let error = read(&no_dialog, "Claude Code-credentials", "yatm").unwrap_err();
        assert!(error.contains("user interaction is not allowed"));
    }

    #[test]
    fn writes_send_the_secret_only_on_stdin_and_reread_the_item() {
        let security = FakeSecurity::holding("Claude Code-credentials", "yatm", b"old");
        let value = br#"{"claudeAiOauth":{"accessToken":"new","refreshToken":"it's \"quoted\""}}"#;
        write(&security, "Claude Code-credentials", "yatm", value).unwrap();

        let calls = security.calls();
        assert_eq!(calls[0].0, vec!["-i".to_owned()]);
        assert_eq!(calls[0].2, SECURITY_TIMEOUT);
        assert!(calls
            .iter()
            .flat_map(|(args, _, _)| args)
            .all(|arg| { !arg.contains("new") && !arg.contains("quoted") }));
        let input = calls[0].1.as_deref().unwrap();
        assert!(input
            .starts_with("add-generic-password -U -s \"Claude Code-credentials\" -a \"yatm\" -X "));
        assert_eq!(calls[1].0, read_call("Claude Code-credentials", "yatm"));
        assert_eq!(
            read(&security, "Claude Code-credentials", "yatm")
                .unwrap()
                .as_deref(),
            Some(value.as_slice())
        );
    }

    #[test]
    fn quotes_in_the_account_are_escaped_for_the_interactive_parser() {
        let security = FakeSecurity::holding("Claude Code-credentials", "ya\"tm", b"old");
        write(&security, "Claude Code-credentials", "ya\"tm", b"{\"a\":1}").unwrap();
        let calls = security.calls();
        let input = calls[0].1.as_deref().unwrap();
        assert!(input.contains("-a \"ya\\\"tm\" -X "));
    }

    #[test]
    fn an_update_that_exceeds_the_interactive_line_is_refused_before_the_tool_runs() {
        let security = FakeSecurity::holding("Claude Code-credentials", "yatm", b"old");
        let value = vec![b'a'; INTERACTIVE_LINE_LIMIT];
        assert!(write(&security, "Claude Code-credentials", "yatm", &value).is_err());
        assert!(security.calls().is_empty());
        assert_eq!(
            read(&security, "Claude Code-credentials", "yatm")
                .unwrap()
                .as_deref(),
            Some(b"old".as_slice())
        );
    }

    #[test]
    fn a_write_the_tool_accepts_without_storing_is_an_error() {
        let security = FakeSecurity {
            service: "Claude Code-credentials".into(),
            account: "yatm".into(),
            item: Mutex::new(Some(b"old".to_vec())),
            ignore_writes: true,
            ..FakeSecurity::default()
        };
        assert!(write(&security, "Claude Code-credentials", "yatm", b"new").is_err());
    }
}
