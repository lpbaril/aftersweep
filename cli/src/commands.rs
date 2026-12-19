//! The `scan` and `conversation` commands. Both only read. They write to the `out` and `err` they
//! are given (the binary passes stdout and stderr) and return the exit code: 0 success, 1 refused
//! or failed (details on `err`). Usage errors (2) are the argument parser's.

use crate::authors::is_valid_conversation_id;
use crate::clock::SystemClock;
use crate::detect::Detector;
use crate::git::Git;
use crate::location;
use crate::model::{AgentTag, Author, codes};
use crate::output::{json, text};
use crate::paths;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The home folder: `HOME` on Unix, `USERPROFILE` on Windows; it must be an absolute path.
pub fn home_folder() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    match std::env::var_os(name).map(PathBuf::from) {
        Some(home) if home.is_absolute() => Ok(home),
        Some(home) => Err(format!(
            "the home folder ({name}) is not an absolute path: {}",
            paths::display(&home)
        )),
        None => Err(format!("the home folder is not known ({name} is not set)")),
    }
}

/// The detector for this computer: its git, clock, cloud folders, processes and agent histories.
pub fn live_detector(home: &Path, extra_roots: Vec<PathBuf>) -> Result<Detector, String> {
    let git = Git::find().map_err(|e| format!("git can't be used: {e}"))?;
    Ok(Detector::new(
        home.to_path_buf(),
        extra_roots,
        git,
        Box::new(SystemClock),
        location::detect(home),
    ))
}

/// `aftersweep scan`: the report (or with `json`, the schema 1 document and nothing else) on
/// `out`, progress on `err`. `home` and `now` are for showing paths and ages.
pub fn scan(
    detector: &Detector,
    json: bool,
    home: &Path,
    now: SystemTime,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let _ = writeln!(err, "Scanning for agent leftovers (read-only)…");
    let found = detector.scan();
    let items: usize = found.groups.iter().map(|g| g.items.len()).sum();
    let _ = writeln!(
        err,
        "Found {items} item(s) in {} group(s), {} kept as project data, {} scan problem(s).",
        found.groups.len(),
        found
            .protected
            .iter()
            .filter(|p| p.refused.is_some())
            .count(),
        found.problems.len()
    );
    let document = if json {
        json::render(&found) + "\n"
    } else {
        text::render(&found, home, now)
    };
    match out
        .write_all(document.as_bytes())
        .and_then(|()| out.flush())
    {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "aftersweep: could not write the report: {e}");
            1
        }
    }
}

/// Runs `command`; a panic in it is exit 1 with a message on `err` (the panic itself is reported
/// on stderr by the standard hook), never Rust's exit code 101.
pub fn guarded(command: impl FnOnce() -> u8, err: &mut dyn Write) -> u8 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(command)) {
        Ok(code) => code,
        Err(_) => {
            let _ = writeln!(
                err,
                "aftersweep: internal error; the command stopped (it changes nothing)"
            );
            1
        }
    }
}

/// Why no command can reopen an item's conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The author has no conversation id.
    NoConversation,
    /// The id isn't of the form its agent uses (design rule 11).
    InvalidConversationId,
}

/// The shell a `cd` is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// sh, bash, zsh: single quotes.
    Posix,
    /// PowerShell: a literal path in single quotes. (No `cmd` commands for arbitrary paths:
    /// design rule 11.)
    PowerShell,
}

impl Shell {
    /// PowerShell on Windows, POSIX elsewhere.
    pub fn native() -> Shell {
        if cfg!(windows) {
            Shell::PowerShell
        } else {
            Shell::Posix
        }
    }
}

/// What reopens a conversation: go to `folder`, then run `command` (built from a fixed template
/// per agent and the validated id; no prompt is sent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeCommand {
    pub folder: PathBuf,
    pub command: String,
}

impl ResumeCommand {
    /// The `cd` to `folder` for `shell`, or `None` when its name can't be written safely as a
    /// command: it isn't valid Unicode, or it holds a control or formatting character (which
    /// would be printed raw to the terminal).
    pub fn cd(&self, shell: Shell) -> Option<String> {
        let path = self.folder.to_str()?;
        if path.chars().any(paths::is_control) {
            return None;
        }
        Some(match shell {
            // Swift's `shellQuote`.
            Shell::Posix => format!("cd '{}'", path.replace('\'', "'\\''")),
            // PowerShell reads ‘ ’ ‚ ‛ as single quotes too; each is doubled inside one.
            Shell::PowerShell => {
                let mut quoted = String::new();
                for c in path.chars() {
                    if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                        quoted.push(c);
                    }
                    quoted.push(c);
                }
                format!("Set-Location -LiteralPath '{quoted}'")
            }
        })
    }
}

/// The command that reopens `author`'s conversation in `folder` (port of Swift's
/// `checkedOpenCommand`): `codex resume <id>`, `claude --resume <id>` or `bb thread open <id>`
/// (as Swift, R21). The id is checked again here, whatever found it.
pub fn resume_command(author: &Author, folder: &Path) -> Result<ResumeCommand, OpenError> {
    let id = author
        .conversation_id
        .as_deref()
        .ok_or(OpenError::NoConversation)?;
    if !is_valid_conversation_id(author.agent, id) {
        return Err(OpenError::InvalidConversationId);
    }
    let words: &[&str] = match author.agent {
        AgentTag::Codex => &["codex", "resume", id],
        AgentTag::Claude => &["claude", "--resume", id],
        AgentTag::Bb => &["bb", "thread", "open", id],
    };
    Ok(ResumeCommand {
        folder: folder.to_path_buf(),
        command: words.join(" "),
    })
}

/// `aftersweep conversation <path>`: prints the commands that reopen the conversation that made
/// the leftover at `path` (a `cd` to its main checkout, or to the home folder, as Swift's "Open
/// Original Conversation", then the resume command). Exit 1, with the reason on `err`, when the
/// path isn't a leftover the scan would list, or no conversation is known for it.
pub fn conversation(
    detector: &Detector,
    path: &Path,
    home: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let shown = paths::display(path);
    let Some(item) = detector.classify(path) else {
        let _ = writeln!(
            err,
            "aftersweep: {shown} is not a leftover the scan would list (or it is kept as project data): no conversation to reopen"
        );
        return 1;
    };
    let Some(author) = &item.author else {
        let why = if item.has_problem(codes::HISTORY_UNREADABLE) {
            "some agent history could not be read, so its author is unknown"
        } else {
            "no agent history names it"
        };
        let _ = writeln!(err, "aftersweep: no conversation found for {shown}: {why}");
        return 1;
    };
    let folder = match &item.project {
        Some(project) => project.clone(),
        None => paths::resolve(home).unwrap_or_else(|_| home.to_path_buf()),
    };
    let open = match resume_command(author, &folder) {
        Ok(open) => open,
        Err(OpenError::NoConversation) => {
            let _ = writeln!(
                err,
                "aftersweep: no conversation found for {shown}: {} made it (going by a marker), but no conversation of it names it",
                text::shown(&author.agent_name)
            );
            return 1;
        }
        Err(OpenError::InvalidConversationId) => {
            let _ = writeln!(
                err,
                "aftersweep: the conversation id found for {shown} is not a valid {} id",
                text::shown(&author.agent_name)
            );
            return 1;
        }
    };
    let _ = writeln!(
        err,
        "{} conversation that made {shown}; these commands reopen it (no prompt is sent):",
        text::shown(&author.agent_name)
    );
    let mut lines = String::new();
    match open.cd(Shell::native()) {
        Some(cd) => lines.push_str(&format!("{cd}\n")),
        None => {
            let _ = writeln!(
                err,
                "Run it in {} (that folder's name can't be written safely as a command).",
                paths::display(&open.folder)
            );
        }
    }
    lines.push_str(&format!("{}\n", open.command));
    match out.write_all(lines.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "aftersweep: could not write the command: {e}");
            1
        }
    }
}
