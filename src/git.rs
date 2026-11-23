//! What git says of a session's folder, asked when the page opens the session.

use crate::json::{Json, obj};
use crate::sys;
use std::fs;
use std::path::Path;
use std::time::Duration;

/// The files of a session's folder as they stand against their last commit, read off git: whoever changed
/// them (the session's edits, its shell, the user), new files counted whole. None outside a repository,
/// and the inspector keeps the files the transcript names.
pub fn changes(cwd: &str) -> Option<Json> {
    let git = |args: &[&str]| sys::output(std::process::Command::new("git").arg("-C").arg(cwd).args(args), Duration::from_secs(5));
    let num = |n: &str| n.parse::<u64>().unwrap_or(0); // "-" for a binary file
    let mut files: Vec<Json> = git(&["diff", "--numstat", "--relative", "HEAD"])?
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let (plus, minus, file) = (p.next()?, p.next()?, p.next()?);
            Some(obj([("file", file.into()), ("plus", num(plus).into()), ("minus", num(minus).into())]))
        })
        .collect();
    // ponytail: 200 new files at most, a folder git does not ignore could hold thousands
    for f in git(&["ls-files", "--others", "--exclude-standard"]).unwrap_or_default().lines().take(200) {
        let lines = fs::read_to_string(Path::new(cwd).join(f)).map_or(0, |t| t.lines().count() as u64);
        files.push(obj([("file", f.into()), ("plus", lines.into()), ("minus", 0u64.into())]));
    }
    Some(Json::Arr(files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_a_session_are_what_git_says_against_the_last_commit() {
        let dir = std::env::temp_dir().join(format!("dakor-changes-{}", sys::random_hex(4).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success(), "git {args:?}");
        fs::write(dir.join("tide.txt"), "a\nb\nc\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "first"]);
        assert_eq!(changes(&dir.to_string_lossy()).unwrap().to_string(), "[]", "nothing since the commit");
        fs::write(dir.join("tide.txt"), "a\nB\nc\nd\n").unwrap();
        fs::write(dir.join("new.txt"), "x\ny\n").unwrap();
        assert_eq!(changes(&dir.to_string_lossy()).unwrap().to_string(), r#"[{"file":"tide.txt","plus":2,"minus":1},{"file":"new.txt","plus":2,"minus":0}]"#);
        assert!(changes(&std::env::temp_dir().join("dakor-no-such-folder").to_string_lossy()).is_none(), "outside a repository");
        let _ = fs::remove_dir_all(&dir);
    }
}
