//! The errors the page can meet. Each has a key of the page's dictionary, which says it in the page's
//! language, and its English text, for the logs, the journal and a page that does not have the key.
//! A function whose error reaches the page returns a `PageError`: no error gets there without a key.

use crate::json::{Json, obj};
use std::{fmt, io};

#[derive(Clone, Debug, PartialEq)]
pub enum PageError {
    NoTerminal,
    Instruct,
    WhichSession,
    SessionRequired,
    NotStopped,
    Lang,
    StopNone,
    Gone,
    GroupName,
    NoGroup,
    Folder,
    Model,
    Mode,
    Resume,
    FirstInstruction,
    Action,
    File,
    Prompts,
    PromptsMax,
    PromptsItem,
    StartName,
    NoMode,
    ModeStuck,
    ModeAbsent,
    /// With Claude Code's version.
    Unvalidated(String),
    NoRule,
    /// With the action asked, as the page sent it.
    NotForPermission(String),
    NotForQuestion(String),
    NotForDenial(String),
    /// With the question left without a valid answer.
    NoAnswer(String),
    CmdInstruction,
    NoLan,
    /// With the program looked for.
    NotInPath(String),
    /// What the system refused (a file, a pipe, a process), in the system's words.
    System(String),
}

impl PageError {
    /// Its key, its English text, and the one value the text takes in braces, if any.
    fn parts(&self) -> (&'static str, &'static str, Option<(&'static str, &str)>) {
        use PageError::*;
        match self {
            NoTerminal => ("err.term", "No such terminal.", None),
            Instruct => ("err.instruct", "An instruction needs a session and some text.", None),
            WhichSession => ("err.which", "Which session?", None),
            SessionRequired => ("err.which", "session required", None),
            NotStopped => ("err.notstopped", "This session is not a stopped one.", None),
            Lang => ("err.lang", "Unknown language.", None),
            StopNone => ("err.stopnone", "Stop needs sessions that are running.", None),
            Gone => ("err.gone", "Already answered, or the session moved on.", None),
            GroupName => ("err.group.name", "A group needs a name of 1 to 40 characters on one line.", None),
            NoGroup => ("err.group.none", "No such group.", None),
            Folder => ("err.folder", "That folder does not exist.", None),
            Model => ("err.model", "Unknown model.", None),
            Mode => ("err.mode", "Unknown mode.", None),
            Resume => ("err.resume", "Unknown session to resume.", None),
            FirstInstruction => ("err.first", "A first instruction is 8000 characters at most.", None),
            Action => ("err.action", "Unknown action.", None),
            File => ("err.file", "A file of 1 byte to 25 MB.", None),
            Prompts => ("err.prompts", "Shortcuts come as a list.", None),
            PromptsMax => ("err.prompts.max", "10 shortcuts at most.", None),
            PromptsItem => ("err.prompts.item", "A shortcut has a label (30 characters at most) and a text (8000 at most).", None),
            StartName => ("err.startname", "A name is 1 to 40 characters, without \" % ! ^ & | < > and not starting with a dash.", None),
            NoMode => ("err.mode.none", "Its terminal shows no permission mode.", None),
            ModeStuck => ("err.mode.stuck", "Its terminal did not change mode.", None),
            ModeAbsent => ("err.mode.absent", "This mode is not in its Shift+Tab cycle.", None),
            Unvalidated(version) => ("err.unvalidated", "Claude Code {version} is not validated with Dakor: decide in its terminal.", Some(("version", version))),
            NoRule => ("err.rule", "no rule can be added for this request", None),
            NotForPermission(action) => ("err.apply.permission", "{action} does not apply to a permission", Some(("action", action))),
            NotForQuestion(action) => ("err.apply.question", "{action} does not apply to a question", Some(("action", action))),
            NotForDenial(action) => ("err.apply.denial", "{action} does not apply to an auto mode denial", Some(("action", action))),
            NoAnswer(question) => ("err.answer.invalid", "no valid answer for \"{question}\"", Some(("question", question))),
            CmdInstruction => ("err.cmd", "claude is a .cmd here: an instruction cannot hold \" % ! ^ & | < > or a line break.", None),
            NoLan => ("err.lan", "This computer is on no private network (home or office): nothing to open.", None),
            NotInPath(program) => ("err.path", "{program} is not in PATH", Some(("program", program))),
            System(error) => ("err.system", "{error}", Some(("error", error))),
        }
    }

    #[cfg(test)]
    fn key(&self) -> &'static str {
        self.parts().0
    }

    /// Its English text.
    pub fn text(&self) -> String {
        match self.parts() {
            (_, text, Some((name, value))) => text.replace(&format!("{{{name}}}"), value),
            (_, text, None) => text.to_string(),
        }
    }

    /// What the page gets: the English text, the key, and under `vars` the value the dictionary's text takes.
    pub fn to_json(&self) -> Json {
        let (key, _, value) = self.parts();
        obj([("error", self.text().into()), ("code", key.into()), ("vars", value.map(|(name, value)| obj([(name, value.into())])).into())])
    }
}

impl fmt::Display for PageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text())
    }
}

impl From<io::Error> for PageError {
    fn from(e: io::Error) -> PageError {
        PageError::System(e.to_string())
    }
}

/// One error of each kind.
#[cfg(test)]
fn each() -> Vec<PageError> {
    use PageError::*;
    let with = String::new;
    let all = vec![
        NoTerminal,
        Instruct,
        WhichSession,
        SessionRequired,
        NotStopped,
        Lang,
        StopNone,
        Gone,
        GroupName,
        NoGroup,
        Folder,
        Model,
        Mode,
        Resume,
        FirstInstruction,
        Action,
        File,
        Prompts,
        PromptsMax,
        PromptsItem,
        StartName,
        NoMode,
        ModeStuck,
        ModeAbsent,
        Unvalidated(with()),
        NoRule,
        NotForPermission(with()),
        NotForQuestion(with()),
        NotForDenial(with()),
        NoAnswer(with()),
        CmdInstruction,
        NoLan,
        NotInPath(with()),
        System(with()),
    ];
    // No `_` arm: a new kind does not compile until it is named here, the reminder to add it to the list above.
    match all[0] {
        NoTerminal | Instruct | WhichSession | SessionRequired | NotStopped | Lang | StopNone | Gone | GroupName | NoGroup | Folder | Model | Mode | Resume => {}
        FirstInstruction | Action | File | Prompts | PromptsMax | PromptsItem | StartName | NoMode | ModeStuck | ModeAbsent | Unvalidated(_) | NoRule => {}
        NotForPermission(_) | NotForQuestion(_) | NotForDenial(_) | NoAnswer(_) | CmdInstruction | NoLan | NotInPath(_) | System(_) => {}
    }
    all
}

/// Every English text with its key, as the page's checks read them from the crate's root.
#[cfg(test)]
pub static CODES: std::sync::LazyLock<Vec<(&'static str, &'static str)>> = std::sync::LazyLock::new(|| {
    let pair = |e: &PageError| {
        let (key, text, _) = e.parts();
        (text, key)
    };
    each().iter().map(pair).collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    /// The dictionary lives in the page: this fails for every key that is not there twice.
    #[test]
    fn every_key_is_in_the_page_s_dictionary_in_both_languages() {
        let page = include_str!("../public/index.html");
        let mut missing: Vec<&str> = each().iter().map(PageError::key).filter(|key| page.matches(&format!("'{key}':")).count() < 2).collect();
        missing.dedup();
        assert!(missing.is_empty(), "public/index.html lacks an English and a French text for: {missing:?}");
    }

    /// The texts the journals already written hold, under the keys the page's dictionary has.
    #[test]
    fn an_error_says_the_same_english_under_the_same_key() {
        let known = [
            ("No such terminal.", "err.term"),
            ("An instruction needs a session and some text.", "err.instruct"),
            ("Which session?", "err.which"),
            ("session required", "err.which"),
            ("This session is not a stopped one.", "err.notstopped"),
            ("Unknown language.", "err.lang"),
            ("Stop needs sessions that are running.", "err.stopnone"),
            ("Already answered, or the session moved on.", "err.gone"),
            ("A group needs a name of 1 to 40 characters on one line.", "err.group.name"),
            ("No such group.", "err.group.none"),
            ("That folder does not exist.", "err.folder"),
            ("Unknown model.", "err.model"),
            ("Unknown mode.", "err.mode"),
            ("Unknown session to resume.", "err.resume"),
            ("A first instruction is 8000 characters at most.", "err.first"),
            ("Unknown action.", "err.action"),
            ("A file of 1 byte to 25 MB.", "err.file"),
            ("Shortcuts come as a list.", "err.prompts"),
            ("10 shortcuts at most.", "err.prompts.max"),
            ("A shortcut has a label (30 characters at most) and a text (8000 at most).", "err.prompts.item"),
            ("A name is 1 to 40 characters, without \" % ! ^ & | < > and not starting with a dash.", "err.startname"),
            ("Its terminal shows no permission mode.", "err.mode.none"),
            ("Its terminal did not change mode.", "err.mode.stuck"),
            ("This mode is not in its Shift+Tab cycle.", "err.mode.absent"),
        ];
        let now: Vec<(String, &str)> = each().iter().map(|e| (e.text(), e.key())).collect();
        for (i, (text, key)) in known.iter().enumerate() {
            assert_eq!((now[i].0.as_str(), now[i].1), (*text, *key));
        }
        assert_eq!(PageError::Gone.to_json().to_string(), r#"{"error":"Already answered, or the session moved on.","code":"err.gone"}"#);
        assert_eq!(
            PageError::Unvalidated("9.0.0".into()).to_json().to_string(),
            r#"{"error":"Claude Code 9.0.0 is not validated with Dakor: decide in its terminal.","code":"err.unvalidated","vars":{"version":"9.0.0"}}"#
        );
    }

    #[test]
    fn an_error_with_a_value_says_it_in_its_english_and_hands_it_to_the_dictionary() {
        let said = |e: PageError| (e.text(), e.key());
        assert_eq!(said(PageError::NoRule), ("no rule can be added for this request".into(), "err.rule"));
        assert_eq!(said(PageError::NotForPermission("retry".into())), ("retry does not apply to a permission".into(), "err.apply.permission"));
        assert_eq!(said(PageError::NotForQuestion("allow".into())), ("allow does not apply to a question".into(), "err.apply.question"));
        assert_eq!(said(PageError::NotForDenial("allow".into())), ("allow does not apply to an auto mode denial".into(), "err.apply.denial"));
        assert_eq!(said(PageError::NoAnswer("Ship the plan?".into())), ("no valid answer for \"Ship the plan?\"".into(), "err.answer.invalid"));
        assert_eq!(said(PageError::NotInPath("claude".into())), ("claude is not in PATH".into(), "err.path"));
        let refused = io::Error::new(io::ErrorKind::PermissionDenied, "Access is denied.");
        assert_eq!(PageError::from(refused).to_json().to_string(), r#"{"error":"Access is denied.","code":"err.system","vars":{"error":"Access is denied."}}"#);
    }
}
