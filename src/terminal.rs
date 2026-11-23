//! How Dakor starts a session: checked arguments for claude and its environment. Sessions run in
//! Dakor's own terminals only: no terminal application, no PowerShell, no AppleScript.

use crate::error::PageError;
use crate::json::Json;

pub const MODELS: [&str; 5] = ["", "fable", "opus", "sonnet", "haiku"];
pub const MODES: [&str; 5] = ["", "default", "acceptEdits", "plan", "auto"];

pub struct Start {
    pub cwd: String,
    pub name: String,
    pub model: String,
    pub mode: String,
    pub resume: String, // the id of a session to resume, or empty for a new one
    pub prompt: String, // a first instruction, or empty
}

impl Start {
    pub fn from_json(b: &Json) -> Start {
        let s = |k: &str| b.text(k).to_string();
        Start { cwd: s("cwd"), name: s("name").trim().to_string(), model: s("model"), mode: s("mode"), resume: s("resume"), prompt: s("prompt").trim().to_string() }
    }

    /// Why the request is refused, if it is.
    pub fn check(&self) -> Result<(), PageError> {
        if !std::path::Path::new(&self.cwd).is_dir() {
            return Err(PageError::Folder);
        }
        // Spaces and accents are fine; not what cmd.exe reads itself when claude is a .cmd, nor a leading dash
        // that claude would take for an option.
        let name = self.name.trim();
        if !(1..=40).contains(&name.chars().count()) || name.starts_with('-') || name.chars().any(|c| c.is_control() || "\"%!^&|<>".contains(c)) {
            return Err(PageError::StartName);
        }
        if !MODELS.contains(&self.model.as_str()) {
            return Err(PageError::Model);
        }
        if !MODES.contains(&self.mode.as_str()) {
            return Err(PageError::Mode);
        }
        if self.resume.len() > 64 || !self.resume.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            return Err(PageError::Resume);
        }
        // A Windows command line holds 32767 characters.
        if self.prompt.chars().count() > 8000 {
            return Err(PageError::FirstInstruction);
        }
        Ok(())
    }

    /// claude and its arguments. `extra`: the hooks and the mod when the user's settings lack them.
    pub fn claude(&self, extra: &[String]) -> Vec<String> {
        let mut args = vec!["claude".to_string(), "-n".into(), self.name.clone()];
        if !self.resume.is_empty() {
            args.extend(["--resume".into(), self.resume.clone()]);
        }
        if !self.model.is_empty() {
            args.extend(["--model".into(), self.model.clone()]);
        }
        if !self.mode.is_empty() {
            args.extend(["--permission-mode".into(), self.mode.clone()]);
        }
        args.extend(extra.iter().cloned());
        // After `--`, an instruction starting with a dash is not read as an option.
        if !self.prompt.is_empty() {
            args.extend(["--".into(), self.prompt.clone()]);
        }
        args
    }
}

// What a running Claude Code session sets for the processes it starts. A new tab inherits the
// environment of whoever starts it: with these, Dakor started from inside a session would open
// child sessions (no transcript, not listed by `claude agents`) holding that session's messaging token.
const SESSION_MARKERS: [&str; 10] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
];

/// Dakor's environment without those markers, for a session it starts in its own terminal; a
/// terminal type when there is none.
pub fn session_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = std::env::vars().filter(|(k, _)| !SESSION_MARKERS.contains(&k.as_str())).collect();
    if !env.iter().any(|(k, _)| k == "TERM") {
        env.push(("TERM".into(), "xterm-256color".into()));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> String {
        std::env::temp_dir().to_string_lossy().into_owned()
    }

    fn start(name: &str, model: &str, mode: &str) -> Start {
        Start { cwd: tmp(), name: name.into(), model: model.into(), mode: mode.into(), resume: String::new(), prompt: String::new() }
    }

    #[test]
    fn claude_gets_the_name_model_mode_and_what_connects_it() {
        let extra = ["--settings".to_string(), "/opt/dakor/hooks.json".into()];
        let want = ["claude", "-n", "orchard-1", "--model", "haiku", "--permission-mode", "plan", "--settings", "/opt/dakor/hooks.json"];
        assert_eq!(start("orchard-1", "haiku", "plan").claude(&extra), want);
        let mut first = start("x", "", "");
        first.prompt = "-v fix the tests".into();
        assert_eq!(first.claude(&[]), ["claude", "-n", "x", "--", "-v fix the tests"]);
        let mut back = start("x", "", "");
        back.resume = "0f3c-9a".into();
        assert_eq!(back.claude(&[]), ["claude", "-n", "x", "--resume", "0f3c-9a"]);
    }

    #[test]
    fn anything_odd_is_refused_before_a_terminal_sees_it() {
        let mut s = start("orchard", "", "");
        s.cwd = "/no/such/folder".into();
        assert_eq!(s.check(), Err(PageError::Folder));
        for name in ["", " ", "-n", "--dangerously-skip-permissions", "a|b", "50%", "line\nbreak", &"x".repeat(41), "\"quoted\""] {
            assert!(start(name, "", "").check().is_err(), "{name}");
        }
        for name in ["Analyse des ventes Q3", "Café-crème 2", &"é".repeat(40)] {
            assert!(start(name, "", "").check().is_ok(), "{name}");
        }
        assert_eq!(start("orchard", "gpt", "").check(), Err(PageError::Model));
        assert_eq!(start("orchard", "", "bypassPermissions").check(), Err(PageError::Mode));
        let mut s = start("orchard", "", "");
        s.resume = "abc --dangerously-skip-permissions".into();
        assert_eq!(s.check(), Err(PageError::Resume));
    }
}
