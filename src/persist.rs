//! Dakor's own files in ~/.dakor: written whole, read back, the journal of decisions.

use crate::json::Json;
use crate::sys;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

// About 10 MB of journal in all: the current file and the one before.
pub const JOURNAL_MAX: u64 = 5 * 1024 * 1024;

/// Past `max` bytes, `x.jsonl` becomes `x.1.jsonl`, replacing the one before. A file not there yet has
/// nothing to rotate.
pub fn rotate(file: &Path, max: u64) -> io::Result<()> {
    if fs::metadata(file).is_ok_and(|m| m.len() > max) {
        fs::rename(file, file.with_extension("1.jsonl"))?;
    }
    Ok(())
}

pub fn append(file: &Path, line: &Json) -> io::Result<()> {
    writeln!(fs::OpenOptions::new().create(true).append(true).open(file)?, "{line}")
}

/// Replaces one of Dakor's files whole: written aside, then renamed over it, so a stop in the middle
/// never leaves half a file, which would read as empty. Only its owner reads it: the token is in one.
pub fn save(file: &Path, text: &str) -> io::Result<()> {
    let aside = file.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&aside)?.write_all(text.as_bytes())?;
    fs::rename(&aside, file)
}

// The token Dakor draws is 48 characters; anything this short is not one.
const TOKEN_MIN: usize = 32;

/// The token survives restarts: running sessions keep the hooks they started with. A file that is there
/// but holds no token (emptied, cut, unreadable) stops the start instead of being drawn again: an empty
/// token would open the hook routes to anyone, and a new one would cut every running session and the
/// user's installed hooks off without a word. Only a missing file gets a new token.
pub fn token(home: &Path) -> Result<String, String> {
    fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let file = home.join("token");
    match fs::read_to_string(&file) {
        Ok(kept) => {
            let kept = kept.trim();
            if kept.len() < TOKEN_MIN || !kept.chars().all(|c| c.is_ascii_graphic()) {
                return Err(format!(
                    "{} holds no token ({TOKEN_MIN} characters at least). Delete it to draw a new one, then run `dakor install` and restart the sessions: they hold the old one.",
                    file.display()
                ));
            }
            Ok(kept.to_string())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let token = sys::random_hex(24).map_err(|e| e.to_string())?;
            save(&file, &token).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok(token)
        }
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// The last `n` journal lines, newest first, the file before the current one included.
pub fn journal_tail(file: &Path, n: usize) -> Vec<Json> {
    let text = [file.with_extension("1.jsonl"), file.to_path_buf()].iter().filter_map(|f| fs::read_to_string(f).ok()).collect::<String>();
    text.lines().rev().take(n).filter_map(|l| Json::parse(l).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::obj;

    fn home() -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!("dakor-persist-{}", sys::random_hex(6).unwrap()));
        fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn a_token_is_drawn_once_and_a_file_without_one_stops_the_start() {
        let home = home();
        let first = token(&home).unwrap();
        assert_eq!(first.len(), 48);
        assert_eq!(token(&home).unwrap(), first, "kept across starts");
        fs::write(home.join("token"), format!("{first}\n")).unwrap();
        assert_eq!(token(&home).unwrap(), first, "a line end is not part of it");
        for emptied in ["", "  \n", "abc", &"a b".repeat(20)] {
            fs::write(home.join("token"), emptied).unwrap();
            let refused = token(&home).unwrap_err();
            assert!(refused.contains("holds no token"), "{emptied:?}: {refused}");
            assert_eq!(fs::read_to_string(home.join("token")).unwrap(), emptied, "never drawn again over the file");
        }
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_journal_keeps_two_files() {
        let home = home();
        let file = home.join("journal.jsonl");
        for n in 0..3u64 {
            append(&file, &obj([("n", n.into())])).unwrap();
            rotate(&file, 5).unwrap(); // one line is more than 5 bytes
        }
        append(&file, &obj([("n", 3u64.into())])).unwrap();
        assert_eq!(fs::read_to_string(file.with_extension("1.jsonl")).unwrap(), "{\"n\":2}\n", "the one before is replaced");
        let tail: Vec<String> = journal_tail(&file, 5).iter().map(Json::to_string).collect();
        assert_eq!(tail, [r#"{"n":3}"#, r#"{"n":2}"#], "newest first, across both files");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_journal_that_cannot_be_written_is_an_error_for_the_caller() {
        let home = home();
        // A folder where the file should be: neither opened for writing nor replaced.
        let file = home.join("journal.jsonl");
        fs::create_dir_all(&file).unwrap();
        assert!(append(&file, &obj([("n", 1u64.into())])).is_err());
        let full = home.join("full.jsonl");
        fs::write(&full, "0123456789").unwrap();
        fs::create_dir_all(full.with_extension("1.jsonl").join("held")).unwrap();
        assert!(rotate(&full, 5).is_err(), "the file before cannot be replaced by a folder that is not empty");
        assert!(rotate(&home.join("absent.jsonl"), 5).is_ok(), "nothing to rotate yet");
        fs::remove_dir_all(&home).unwrap();
    }
}
