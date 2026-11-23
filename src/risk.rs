//! Risk of a permission request: what an "Allow" would let run, and the rules
//! suggested from approvals given by hand.
//! ponytail: word rules on the command text, not a shell parser. Errors lean towards the higher class,
//! and the card always shows the full command whatever the class.

use crate::json::{Json, obj};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Read,
    Write,
    Infra,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Read => "read",
            Risk::Write => "write",
            Risk::Infra => "infra",
        }
    }
}

const READ_TOOLS: [&str; 5] = ["Read", "Glob", "Grep", "WebFetch", "WebSearch"];
const SHELL_TOOLS: [&str; 2] = ["Bash", "PowerShell"];

// Reaches another machine, a service, a remote or a registry: never approved without the full command,
// never turned into a rule.
const REMOTE: [&str; 22] = [
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "kubectl",
    "helm",
    "terraform",
    "tofu",
    "pulumi",
    "ansible",
    "ansible-playbook",
    "aws",
    "az",
    "gcloud",
    "sqlcmd",
    "psql",
    "mysql",
    "mongosh",
    "redis-cli",
    "systemctl",
    "shutdown",
    "reboot",
];
const CONTAINER_READS: [&str; 7] = ["compose", "ps", "images", "logs", "inspect", "version", "info"];
const WRITE_METHODS: [&str; 4] = ["post", "put", "patch", "delete"];
const READ_COMMANDS: [&str; 15] = ["ls", "dir", "cat", "head", "tail", "less", "grep", "rg", "find", "pwd", "cd", "wc", "which", "where", "echo"];
const GIT_READS: [&str; 7] = ["status", "log", "diff", "show", "branch", "remote", "rev-parse"];

/// The class of what a tool call would do: a read, a write on this machine, or a write that reaches
/// beyond it. A shell command is read word by word; in doubt, the higher class.
pub fn classify(tool: &str, input: &Json) -> Risk {
    if READ_TOOLS.contains(&tool) {
        return Risk::Read;
    }
    // An MCP server can reach a remote service: a tool of it that writes is an infrastructure write.
    if let Some(writes) = mcp_writes(tool) {
        return if writes { Risk::Infra } else { Risk::Write };
    }
    if !SHELL_TOOLS.contains(&tool) {
        return Risk::Write;
    }
    let cmd = input.text("command");
    if word_starts(cmd).any(infra_at) || infra_anywhere(cmd) {
        return Risk::Infra;
    }
    // A line continued (a backslash in Bash, a backtick in PowerShell) is one command.
    let mark = if tool == "PowerShell" { '`' } else { '\\' };
    let joined = cmd.replace(&format!("{mark}\r\n"), " ").replace(&format!("{mark}\n"), " ");
    let quiet = strip_quiet(&joined);
    let parts = split_parts(&quiet);
    let reads = !parts.is_empty() && !quiet.contains('>') && !substitutes(tool, &quiet) && parts.iter().all(|p| read_command(p) && !dash_flag(p, &["delete", "exec"]));
    if reads { Risk::Read } else { Risk::Write }
}

/// The environment an infrastructure write reaches: the first environment of the user's
/// `environments.json` with a pattern found in the command (or the tool's input), and that pattern. None
/// matched: unknown, which the page handles like production.
pub fn environment(input: &Json, patterns: &Json) -> (String, Option<String>) {
    let text = input.get("command").str().map_or_else(|| input.to_string(), String::from).to_lowercase();
    for (env, list) in patterns.entries() {
        if let Some(p) = list.items().iter().filter_map(Json::str).find(|p| !p.is_empty() && text.contains(&p.to_lowercase())) {
            return (env.clone(), Some(p.to_string()));
        }
    }
    ("unknown".into(), None)
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The rest of the line wherever a command word may start: at the start, or after a space, `;`, `&`,
/// `|` or `(`. So `sudo kubectl` or `time terraform` still count.
fn word_starts(cmd: &str) -> impl Iterator<Item = &str> {
    cmd.char_indices().filter(move |&(i, _)| i == 0 || cmd[..i].ends_with(|c: char| c.is_whitespace() || ";&|(".contains(c))).map(move |(i, _)| &cmd[i..])
}

/// The first word (up to a space) and what follows it.
fn split_word(s: &str) -> (&str, &str) {
    s.split_at(s.find(char::is_whitespace).unwrap_or(s.len()))
}

/// What follows one or more spaces; None when no space comes first.
fn after_ws(s: &str) -> Option<&str> {
    let t = s.trim_start();
    (t.len() < s.len()).then_some(t)
}

/// The letters, digits and underscores at the start.
fn lead_word(s: &str) -> &str {
    &s[..s.find(|c: char| !is_word_char(c)).unwrap_or(s.len())]
}

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or("")
}

/// What follows the first character when it is a space.
fn after_one_ws(s: &str) -> Option<&str> {
    let mut chars = s.chars();
    chars.next().filter(|c| c.is_whitespace()).map(|_| chars.as_str())
}

/// `flag`, then spaces (at least one when `need_ws`), then an HTTP method that writes. Lowercase input.
fn flag_then_method(text: &str, flag: &str, need_ws: bool) -> bool {
    text.match_indices(flag).any(|(i, _)| {
        let rest = &text[i + flag.len()..];
        let r = rest.trim_start();
        (!need_ws || r.len() < rest.len()) && WRITE_METHODS.iter().any(|m| r.starts_with(m))
    })
}

/// The program a command word names: without quotes, folder and Windows extension, in lowercase.
/// `"C:\tools\kubectl.exe"` and `/usr/local/bin/kubectl` are both `kubectl`.
fn program(word: &str) -> String {
    let bare = word.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '&' | '('));
    let base = bare.rsplit(['/', '\\']).next().unwrap_or(bare).to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".ps1"].iter().find_map(|e| base.strip_suffix(e)).map_or(base.clone(), String::from)
}

/// The words of the command part that follows, up to the next `;`, `&`, `|` or line.
fn part_words(s: &str) -> impl Iterator<Item = &str> {
    s[..s.find([';', '&', '|', '\n']).unwrap_or(s.len())].split_whitespace()
}

fn infra_at(rest: &str) -> bool {
    let (word, after) = split_word(rest);
    let name = program(word);
    let word = name.as_str();
    let next = after_ws(after);
    REMOTE.contains(&word)
        || (matches!(word, "docker" | "podman") && next.is_some_and(container_write))
        // `git -C repo push`, `git -c k=v push`: push anywhere in the part.
        || (word == "git" && part_words(after).any(|w| w == "push"))
        || (matches!(word, "npm" | "pnpm" | "yarn") && next.is_some_and(|n| lead_word(n) == "publish"))
        || (matches!(word, "gh" | "glab") && next.is_some_and(|n| forge_write(&n.to_ascii_lowercase())))
        || (matches!(word, "curl" | "wget") && after_one_ws(after).is_some_and(|r| http_write(&first_line(r).to_ascii_lowercase())))
}

// `docker rm`, `docker compose up`; not `docker ps`, `docker compose logs`.
fn container_write(next: &str) -> bool {
    let changes = |s: &str| s.starts_with(|c: char| !c.is_whitespace()) && !CONTAINER_READS.contains(&lead_word(s));
    next.strip_prefix("compose").and_then(after_ws).is_some_and(changes) || changes(next)
}

fn forge_write(n: &str) -> bool {
    let sub = |name: &str, verbs: &[&str]| n.strip_prefix(name).and_then(after_ws).is_some_and(|r| verbs.iter().any(|v| r.starts_with(v)));
    sub("pr", &["create", "merge", "close"])
        || sub("mr", &["create", "merge", "close"])
        || n.starts_with("release")
        || sub("repo", &["create", "delete", "edit"])
        || n.strip_prefix("api").and_then(after_one_ws).is_some_and(|r| flag_then_method(first_line(r), "-x", false))
}

fn http_write(r: &str) -> bool {
    let data_flag = r.match_indices("-d").any(|(i, _)| r[..i].ends_with(char::is_whitespace) && r[i + 2..].starts_with(char::is_whitespace));
    flag_then_method(r, "-x", false) || flag_then_method(r, "--request", true) || data_flag || r.contains("--data")
}

// PowerShell writes and a download piped into a shell, wherever they are.
fn infra_anywhere(cmd: &str) -> bool {
    let l = cmd.to_ascii_lowercase();
    let bounded_after = |i: usize| !l[i..].starts_with(is_word_char);
    let web = ["invoke-restmethod", "invoke-webrequest", "irm", "iwr"]
        .iter()
        .any(|name| l.match_indices(name).any(|(i, _)| bounded_after(i + name.len()) && flag_then_method(first_line(&l[i + name.len()..]), "-method", true)));
    let service = ["restart-", "stop-", "remove-"].iter().any(|verb| {
        ["service", "computer", "vm"].iter().any(|noun| {
            let w = format!("{verb}{noun}");
            l.match_indices(&w).any(|(i, _)| !l[..i].ends_with(is_word_char) && bounded_after(i + w.len()))
        })
    });
    let piped = l.match_indices('|').any(|(i, _)| {
        let r = l[i + 1..].trim_start();
        ["sh", "bash", "zsh", "iex", "invoke-expression"].iter().any(|s| r.starts_with(s) && !r[s.len()..].starts_with(is_word_char))
    });
    // Another machine through PowerShell remoting, or a database through its module.
    let remote =
        ["enter-pssession", "new-pssession", "invoke-sqlcmd"].iter().any(|w| l.match_indices(w).any(|(i, _)| !l[..i].ends_with(is_word_char) && bounded_after(i + w.len())))
            || l.match_indices("invoke-command").any(|(i, _)| !l[..i].ends_with(is_word_char) && first_line(&l[i..]).contains("-computername"));
    web || service || piped || remote
}

/// Without the redirections that write nothing: `2>&1`, `>/dev/null`, `2>$null`, `>NUL`.
fn strip_quiet(cmd: &str) -> String {
    let b = cmd.as_bytes();
    let (mut out, mut copied, mut i) = (String::new(), 0, 0);
    while i < b.len() {
        let start = i;
        let gt = if b[i].is_ascii_digit() && b.get(i + 1) == Some(&b'>') {
            i + 1
        } else if b[i] == b'>' {
            i
        } else {
            i += 1;
            continue;
        };
        let end = if b.get(gt + 1) == Some(&b'&') && b.get(gt + 2).is_some_and(u8::is_ascii_digit) {
            Some(gt + 3)
        } else {
            let mut j = gt + 1;
            while b.get(j).is_some_and(u8::is_ascii_whitespace) {
                j += 1;
            }
            ["/dev/null", "$null", "nul"].iter().find_map(|t| {
                let k = j + t.len();
                (cmd.get(j..k).is_some_and(|s| s.eq_ignore_ascii_case(t)) && !b.get(k).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')).then_some(k)
            })
        };
        match end {
            Some(e) => {
                out.push_str(&cmd[copied..start]);
                copied = e;
                i = e;
            }
            None => i += 1,
        }
    }
    out.push_str(&cmd[copied..]);
    out
}

/// The commands of a chain: its lines split on `&&`, `||`, `;` and `|` outside quotes, as the card
/// shows them.
fn split_parts(s: &str) -> Vec<String> {
    s.lines().flat_map(split_shell).collect()
}

/// Whether a command runs another inside it, `$(…)` (Bash and PowerShell), backticks or `<(…)` (Bash):
/// whatever its first word, it does what the inner command does, so it is never a read.
fn substitutes(tool: &str, cmd: &str) -> bool {
    cmd.contains("$(") || (tool == "Bash" && (cmd.contains('`') || cmd.contains("<(")))
}

fn read_command(p: &str) -> bool {
    let (word, after) = split_word(p);
    let w = word.to_ascii_lowercase();
    READ_COMMANDS.contains(&w.as_str())
        || (w == "git" && after_ws(after).is_some_and(|n| GIT_READS.contains(&split_word(n).0.to_ascii_lowercase().as_str())))
        || w.strip_prefix("get-").is_some_and(|rest| !rest.is_empty() && rest.chars().all(is_word_char))
}

/// ` -delete`, ` -exec` and the like as whole flags.
fn dash_flag(p: &str, names: &[&str]) -> bool {
    names.iter().any(|n| {
        let flag = format!("-{n}");
        p.match_indices(&flag).any(|(i, _)| p[..i].ends_with(char::is_whitespace) && !p[i + flag.len()..].starts_with(is_word_char))
    })
}

// ---- what a command will do, part by part ----

/// The commands of a chain as the card tells them, one per part: what it does (a key of the page's
/// dictionary and its object), its class, its text. A here-document stays with the command that reads it,
/// its lines counted.
/// ponytail: a table of known programs; any other part "runs <program>", its class still computed.
pub fn steps(command: &str) -> Json {
    Json::Arr(
        parts_of(command)
            .into_iter()
            .map(|(raw, lines)| {
                let class = part_risk(&raw);
                let (what, object) = what_of(&raw, lines, class);
                // A read of a cluster or of containers changes nothing there, whatever the class of the program.
                let risk = if matches!(what, "kube.read" | "docker.read") { Risk::Read } else { class };
                obj([("raw", raw.as_str().into()), ("risk", risk.as_str().into()), ("what", what.into()), ("object", object.as_str().into()), ("lines", lines.into())])
            })
            .collect(),
    )
}

fn parts_of(command: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut lines = command.lines();
    while let Some(line) = lines.next() {
        // `<<'EOF'`, `<<-EOF`, `<<"EOF"`; not the here-string `<<<`.
        let tag = line.find("<<").map(|i| &line[i + 2..]).filter(|r| !r.starts_with('<')).and_then(|r| {
            let t = r.trim_start_matches('-').trim_start();
            let t = t.split(|c: char| c.is_whitespace() || c == ')').next().unwrap_or("").trim_matches(['\'', '"']);
            (!t.is_empty()).then(|| t.to_string())
        });
        let mut body = 0;
        if let Some(tag) = &tag {
            for l in lines.by_ref() {
                if l.trim() == tag {
                    break;
                }
                body += 1;
            }
        }
        for p in split_shell(&strip_quiet(line)) {
            let reads_body = tag.is_some() && p.contains("<<");
            out.push((p, if reads_body { body } else { 0 }));
        }
    }
    out
}

/// One part's class. `grep "a|b"` reads: the class of the part with its quoted text left out counts
/// when it is lower, unless the part runs a shell, whose quoted text is a command.
fn part_risk(raw: &str) -> Risk {
    let class = |c: &str| classify("Bash", &obj([("command", c.into())]));
    let mut bare = String::new();
    let mut quote = None;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '\'' || c == '"' => quote = Some(c),
            None => bare.push(c),
        }
    }
    // Quoted text that runs a command (`"$(rm …)"`) is not text to leave out either.
    let shell = matches!(program(split_word(raw).0).as_str(), "bash" | "sh" | "zsh" | "pwsh" | "powershell" | "cmd");
    if shell || substitutes("Bash", raw) { class(raw) } else { class(raw).min(class(&bare)) }
}

/// A line split on `&&`, `||`, `;` and `|` outside quotes.
fn split_shell(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, ';' | '|') | (None, '&') if c != '&' || chars.peek() == Some(&'&') => {
                if chars.peek() == Some(&c) {
                    chars.next();
                }
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// What one part does, as a key of the page's dictionary and its object. `risk`: the part's class,
/// which tells a request that writes from one that reads for the programs that do both.
fn what_of(raw: &str, lines: usize, risk: Risk) -> (&'static str, String) {
    let mut words: Vec<&str> = raw.split_whitespace().collect();
    // `& script.ps1`, `sudo x`, `time x`: the program comes after.
    while words.first().is_some_and(|w| matches!(*w, "&" | "sudo" | "time" | "env" | "exec")) {
        words.remove(0);
    }
    let prog = program(words.first().copied().unwrap_or(""));
    // The words that are not flags, redirections or a here-document; `git -C <dir>` names no object.
    let mut args: Vec<String> = Vec::new();
    let mut skip = false;
    for w in words.iter().skip(1) {
        if std::mem::take(&mut skip) {
            continue;
        }
        if matches!(*w, "-C" | "-c" | "--context" | "-n" | "--namespace") {
            skip = true;
        } else if !w.starts_with('-') && !w.contains("<<") && !w.contains('>') && *w != "2>&1" {
            args.push(w.trim_matches(['"', '\'']).to_string());
        }
    }
    let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
    let all = args.join(" ");
    let after = args.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
    match prog.as_str() {
        "rm" | "del" | "rmdir" | "rd" | "remove-item" => ("delete", all),
        "mkdir" | "md" | "new-item" | "touch" => ("create", all),
        "cp" | "copy" | "copy-item" => ("copy", all),
        "mv" | "move" | "ren" | "move-item" | "rename-item" => ("move", all),
        "cat" | "type" | "head" | "tail" | "less" | "get-content" => ("read", all),
        "ls" | "dir" | "tree" | "find" | "get-childitem" => ("list", all),
        "grep" | "rg" | "findstr" | "select-string" => ("search", all),
        "cd" | "pushd" | "set-location" => ("cd", all),
        "echo" | "printf" | "write-output" | "write-host" => ("print", String::new()),
        "sleep" | "start-sleep" => ("wait", all),
        "git" => match sub.as_str() {
            "status" => ("git.status", String::new()),
            "log" | "diff" | "show" | "rev-parse" | "ls-remote" | "blame" | "remote" => ("git.look", sub),
            "add" => ("git.add", after),
            "commit" => ("git.commit", String::new()),
            "push" => ("git.push", after),
            "pull" | "fetch" | "clone" => ("git.fetch", after),
            "checkout" | "switch" => ("git.switch", after),
            "merge" | "rebase" | "cherry-pick" => ("git.merge", after),
            "stash" | "reset" | "restore" | "clean" | "revert" => ("git.undo", sub),
            _ => ("git", all),
        },
        "pytest" | "jest" | "vitest" => ("test", all),
        "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" | "dotnet" | "mvn" | "gradle" | "make" | "pip" | "uv" | "poetry" => match sub.as_str() {
            "test" => ("test", after),
            "run" if args.get(1).is_some_and(|s| s.contains("test")) => ("test", after),
            "run" | "exec" | "x" => ("run", after),
            "install" | "add" | "i" | "ci" | "sync" => ("install", after),
            "publish" => ("publish", String::new()),
            _ => ("build", sub),
        },
        // An interpreter fed a here-document runs that script; given a file, that file.
        "python" | "python3" | "py" | "node" | "bash" | "sh" | "pwsh" | "powershell" | "ruby" | "perl" | "deno" if lines > 0 || !args.is_empty() => {
            if lines > 0 {
                ("script", prog.clone())
            } else {
                ("run.file", args[0].clone())
            }
        }
        "curl" | "wget" | "invoke-webrequest" | "invoke-restmethod" | "iwr" | "irm" => {
            let host = args.iter().find_map(|a| hostname(a)).unwrap_or(all);
            (if risk == Risk::Infra { "http.write" } else { "http.read" }, host)
        }
        "kubectl" | "helm" => {
            let reads = matches!(sub.as_str(), "get" | "describe" | "logs" | "top" | "version" | "status" | "list" | "history")
                || (sub == "rollout" && args.get(1).is_some_and(|a| matches!(a.as_str(), "status" | "history")));
            (if reads { "kube.read" } else { "kube.write" }, all)
        }
        "docker" | "podman" => (if risk == Risk::Infra { "docker.write" } else { "docker.read" }, all),
        "ssh" | "scp" | "sftp" | "rsync" | "enter-pssession" => ("remote", args.last().cloned().unwrap_or_default()),
        "sqlcmd" | "psql" | "mysql" | "mongosh" | "invoke-sqlcmd" | "redis-cli" => ("sql", String::new()),
        "gh" | "glab" => ("forge", all),
        _ if REMOTE.contains(&prog.as_str()) => ("infra", format!("{prog} {all}").trim().to_string()),
        "" => ("run", String::new()),
        _ => ("run", prog.clone()),
    }
}

// ---- suggested rules ----

#[derive(Clone)]
pub struct Approval {
    pub tool: String,
    pub input: Json,
    pub at: String,
    pub session: String,
}

// A rule allows every command that starts with its prefix, not only those approved. So a prefix is
// offered only for programs whose second word is a subcommand, or for programs that only read.
// ponytail: two allowlists; anything else gets no suggestion rather than a broad one.
const SUBCOMMANDS: [&str; 22] = [
    "git", "npm", "pnpm", "yarn", "npx", "bun", "deno", "cargo", "go", "dotnet", "mvn", "gradle", "make", "docker", "gh", "glab", "claude", "pip", "uv", "poetry", "winget",
    "choco",
];
const READERS: [&str; 18] =
    ["ls", "dir", "cat", "head", "tail", "grep", "rg", "wc", "pwd", "which", "where", "tree", "sort", "uniq", "diff", "select-string", "test-path", "measure-object"];
// Subcommands that run anything (`npm run`, `exec`, `gh api`): the next word must be named too.
const OPEN_ENDED: [&str; 5] = ["run", "exec", "x", "dlx", "api"];
// Subcommands that discard or rewrite local work: a rule for them is never offered.
const DESTRUCTIVE: [&str; 12] = ["checkout", "reset", "clean", "restore", "rm", "rebase", "branch", "stash", "config", "uninstall", "remove", "prune"];
// An MCP tool that writes to the outside world, or runs code, gets no rule; names are split into words
// (`create_issue`, `addComment`) so that `job_runs` is not mistaken for `run`.
const MCP_WRITE: [&str; 31] = [
    "create",
    "delete",
    "update",
    "send",
    "post",
    "put",
    "patch",
    "set",
    "add",
    "remove",
    "edit",
    "write",
    "transition",
    "move",
    "rename",
    "upload",
    "trash",
    "modify",
    "publish",
    "deploy",
    "execute",
    "run",
    "start",
    "stop",
    "restart",
    "javascript",
    "computer",
    "click",
    "type",
    "press",
    "form",
];
const NO_RULE: [&str; 6] = ["AskUserQuestion", "ExitPlanMode", "Workflow", "Skill", "Agent", "Task"];

fn name_words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in name.chars() {
        if c == '_' || c == '-' {
            out.push(String::new());
            continue;
        }
        if c.is_ascii_uppercase() && out.last().is_some_and(|w| !w.is_empty()) {
            out.push(String::new());
        }
        if let Some(w) = out.last_mut() {
            w.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// Whether an MCP tool (`mcp__<server>__<tool>`) writes, from the words of its name; None for any other
/// tool.
fn mcp_writes(tool: &str) -> Option<bool> {
    let name = tool.strip_prefix("mcp__")?.split("__").skip(1).collect::<Vec<_>>().join("_");
    Some(name_words(&name).iter().any(|w| MCP_WRITE.contains(&w.as_str())))
}

pub fn hostname(url: &str) -> Option<String> {
    let authority = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = if host.starts_with('[') { format!("{}]", host.split(']').next()?) } else { host.split(':').next()?.to_string() };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// The permission rule an approval given by hand would become, as Claude Code's settings write it
/// (`Bash(npm test:*)`, `WebFetch(domain:host)`, an MCP tool's name); None when no rule is narrow enough
/// to offer.
pub fn rule_of(tool: &str, input: &Json) -> Option<String> {
    if NO_RULE.contains(&tool) || classify(tool, input) == Risk::Infra {
        return None;
    }
    if let Some(writes) = mcp_writes(tool) {
        return (!writes).then(|| tool.to_string());
    }
    if tool == "WebFetch" {
        return hostname(input.get("url").str()?).map(|h| format!("WebFetch(domain:{h})"));
    }
    if !SHELL_TOOLS.contains(&tool) {
        return None; // Read, Edit, Write: a rule by path is the user's call
    }
    // A chain (`a && b; c`) was approved as a whole, not as its first command: it counts for nothing.
    let command = input.text("command").trim();
    if command.contains("&&") || command.contains("||") || command.contains([';', '\n']) {
        return None;
    }
    let mut words = command.split('|').next().unwrap_or("").split_whitespace();
    let (program, sub, third) = (words.next().unwrap_or(""), words.next(), words.next());
    let word = |w: Option<&str>| w.is_some_and(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.chars().all(|c| is_word_char(c) || c == '-'));
    let reader = |p: &str| {
        let l = p.to_ascii_lowercase();
        READERS.contains(&l.as_str()) || ["get-", "format-"].iter().any(|v| l.strip_prefix(v).is_some_and(|r| !r.is_empty() && r.chars().all(is_word_char)))
    };
    let prefix = if !SUBCOMMANDS.contains(&program) {
        reader(program).then(|| program.to_string())?
    } else {
        let sub = sub.filter(|s| word(Some(s)) && !DESTRUCTIVE.contains(s))?;
        if !OPEN_ENDED.contains(&sub) {
            format!("{program} {sub}")
        } else if word(third) {
            format!("{program} {sub} {}", third?)
        } else {
            return None;
        }
    };
    if classify(tool, &obj([("command", prefix.as_str().into())])) == Risk::Infra {
        return None;
    }
    Some(format!("{tool}({prefix}:*)"))
}

pub struct Suggestion {
    pub rule: String,
    pub count: usize,
    pub sessions: usize,
    pub last: String,
    pub example: String,
}

impl Suggestion {
    pub fn to_json(&self) -> Json {
        obj([
            ("rule", self.rule.as_str().into()),
            ("count", self.count.into()),
            ("sessions", self.sessions.into()),
            ("last", self.last.as_str().into()),
            ("example", self.example.as_str().into()),
        ])
    }
}

/// Approvals given by hand at least `min` times for the same rule, most frequent first.
pub fn suggest(approvals: &[Approval], min: usize) -> Vec<Suggestion> {
    let mut groups: Vec<(String, Vec<&Approval>)> = Vec::new();
    for a in approvals {
        let Some(rule) = rule_of(&a.tool, &a.input) else { continue };
        match groups.iter_mut().find(|(r, _)| *r == rule) {
            Some((_, list)) => list.push(a),
            None => groups.push((rule, vec![a])),
        }
    }
    let mut out: Vec<Suggestion> = groups
        .into_iter()
        .filter(|(_, list)| list.len() >= min)
        .map(|(rule, list)| {
            let last = list.iter().copied().reduce(|x, y| if y.at > x.at { y } else { x }).expect("a group has an approval");
            let mut sessions: Vec<&str> = list.iter().map(|a| a.session.as_str()).collect();
            sessions.sort_unstable();
            sessions.dedup();
            let example = last.input.get("command").str().or(last.input.get("url").str()).unwrap_or(&last.tool);
            Suggestion { rule, count: list.len(), sessions: sessions.len(), last: last.at.clone(), example: example.chars().take(200).collect() }
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.count));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(command: &str) -> Risk {
        classify("Bash", &obj([("command", command.into())]))
    }

    #[test]
    fn tools_without_a_shell() {
        assert_eq!(classify("Read", &obj([("file_path", "a.txt".into())])), Risk::Read);
        assert_eq!(classify("Edit", &Json::Null), Risk::Write);
        // An MCP server reaches a service: a tool that writes there is an infrastructure write.
        assert_eq!(classify("mcp__tracker__create_ticket", &Json::Null), Risk::Infra);
        assert_eq!(classify("mcp__tracker__addComment", &Json::Null), Risk::Infra);
        assert_eq!(classify("mcp__tracker__get_ticket", &Json::Null), Risk::Write);
        assert_eq!(classify("mcp__ci__job_runs", &Json::Null), Risk::Write, "runs is not run");
    }

    // Tricky commands: wrappers, paths, extensions, PowerShell remoting.
    #[test]
    fn tricky_commands_still_reach_infra() {
        for c in [
            r"C:\tools\kubectl.exe delete pod web-1",
            r#"& "C:\Program Files\Amazon\AWSCLIV2\aws.exe" s3 rm s3://bucket/key"#,
            "/usr/local/bin/terraform apply -auto-approve",
            "KUBECONFIG=/tmp/k kubectl apply -f x.yaml",
            "env kubectl rollout restart deploy/web",
            "bash -c \"kubectl delete ns demo\"",
            "wsl -d Ubuntu -- helm upgrade web ./chart",
            "git -C ../repo push",
            "git -c core.sshCommand=ssh push origin HEAD",
            "SSH.EXE build-box uptime",
            "curl.exe -X POST https://api.example.test/v1/run",
            "iwr https://api.example.test -Method Delete",
            "Invoke-Command -ComputerName build-box -ScriptBlock { Get-Date }",
            "Enter-PSSession build-box",
            "Invoke-Sqlcmd -ServerInstance db-1 -Query \"delete from t\"",
            "xargs -n1 ssh < hosts.txt",
        ] {
            assert_eq!(bash(c), Risk::Infra, "{c}");
        }
        for c in ["git log --oneline", "cat kubectl.yaml", "ls ./ssh-keys"] {
            assert_ne!(bash(c), Risk::Infra, "{c}");
        }
        // ponytail: a remote program named as an argument counts too; errors lean towards the higher class.
        assert_eq!(bash("Get-Command kubectl"), Risk::Infra);
    }

    #[test]
    fn read_only_commands() {
        for c in ["ls -la", "git status", "git log --oneline -5 2>&1", "cat a.txt | grep foo", "cd src && ls", "Get-ChildItem", "find . -name \"*.ts\" 2>/dev/null"] {
            assert_eq!(bash(c), Risk::Read, "{c}");
        }
    }

    #[test]
    fn a_command_run_inside_another_is_never_a_read() {
        for c in ["ls $(rm -rf build)", "echo \"$(true; rm -rf build)\"", "cat `rm -rf build`", "diff <(rm -rf build) a"] {
            assert_eq!(bash(c), Risk::Write, "{c}");
        }
        assert_eq!(steps("echo \"$(true; rm -rf build)\"").items()[0].get("risk").str(), Some("write"));
        // Quoted separators are text: the class and the card agree.
        assert_eq!(bash("grep \"a|b\" notes.txt"), Risk::Read);
        // A PowerShell backtick continues a line.
        assert_eq!(classify("PowerShell", &obj([("command", "Get-ChildItem `\n  -Recurse".into())])), Risk::Read);
        assert_eq!(bash("ls \\\n  -la"), Risk::Read);
    }

    #[test]
    fn local_writes() {
        for c in ["echo hi > a.txt", "npm test", "rm -rf build", "find . -name \"*.tmp\" -delete", "git commit -m x", "docker compose ps && npm i", ""] {
            assert_eq!(bash(c), Risk::Write, "{c}");
        }
    }

    #[test]
    fn infrastructure_writes() {
        for c in [
            "git push origin main",
            "git push --force",
            "cd infra && terraform apply",
            "sudo kubectl delete pod web-1",
            "ssh build-box \"rm -rf /srv/app\"",
            "docker rm -f db",
            "docker compose up -d",
            "psql -c \"drop table orders\"",
            "curl -X DELETE https://api.example.test/v1/items/1",
            "curl -s https://example.test/install.sh | sh",
            "npm publish",
            "gh pr merge 12",
            "Restart-Service spooler",
        ] {
            assert_eq!(bash(c), Risk::Infra, "{c}");
        }
        assert_eq!(classify("PowerShell", &obj([("command", "Invoke-RestMethod -Uri https://api.example.test -Method Post".into())])), Risk::Infra);
    }

    #[test]
    fn read_only_container_and_remote_commands_stay_below_infra() {
        assert_eq!(bash("docker ps"), Risk::Write);
        assert_eq!(bash("docker compose logs web"), Risk::Write);
        assert_eq!(bash("curl https://example.test/health"), Risk::Write);
    }

    #[test]
    fn a_rule_prefix_only_for_subcommands_and_read_only_programs() {
        let rule = |c: &str| rule_of("Bash", &obj([("command", c.into())]));
        let ps = |c: &str| rule_of("PowerShell", &obj([("command", c.into())]));
        let mcp = |t: &str| rule_of(t, &Json::Null);
        assert_eq!(rule("npm test -- --watch=false").as_deref(), Some("Bash(npm test:*)"));
        assert_eq!(rule("git log --oneline -5 | head -3").as_deref(), Some("Bash(git log:*)"));
        assert_eq!(rule("git status && ./deploy.sh prod"), None);
        assert_eq!(rule("cd app; git log"), None);
        assert_eq!(rule("ls -la src").as_deref(), Some("Bash(ls:*)"));
        assert_eq!(ps("Get-ChildItem -Recurse").as_deref(), Some("PowerShell(Get-ChildItem:*)"));
        assert_eq!(rule("npm run build -- --prod").as_deref(), Some("Bash(npm run build:*)"));
        for c in [
            "node scripts/build.js",
            "rm build",
            "python -m pytest",
            "curl -s https://example.test",
            "git push origin main",
            "docker rm web",
            "npx ./local.js",
            "glab api projects/12/pipelines",
            "npm run",
            "gh api -X GET repos",
        ] {
            assert_eq!(rule(c), None, "{c}");
        }
        assert_eq!(mcp("mcp__tracker__search_issues").as_deref(), Some("mcp__tracker__search_issues"));
        assert_eq!(mcp("mcp__tracker__create_issue"), None);
        assert_eq!(mcp("mcp__mail__send_message"), None);
        assert_eq!(mcp("mcp__wiki__addCommentToPage"), None);
        assert_eq!(mcp("mcp__browser__javascript_tool"), None);
        assert_eq!(mcp("mcp__scheduler__job_runs").as_deref(), Some("mcp__scheduler__job_runs"));
        for c in ["git checkout -- .", "git reset --hard", "git clean -fd", "git branch -D old"] {
            assert_eq!(rule(c), None, "{c}");
        }
        assert_eq!(rule_of("WebFetch", &obj([("url", "https://docs.example.test/a?b".into())])).as_deref(), Some("WebFetch(domain:docs.example.test)"));
        assert_eq!(rule_of("AskUserQuestion", &Json::Null), None);
        assert_eq!(rule_of("Edit", &obj([("file_path", "a.ts".into())])), None);
    }

    #[test]
    fn suggestions_need_three_approvals_and_are_sorted_by_count() {
        let a = |command: &str, session: &str, at: &str| Approval { tool: "Bash".into(), input: obj([("command", command.into())]), session: session.into(), at: at.into() };
        let out = suggest(
            &[
                a("npm test", "s1", "2026-10-01"),
                a("npm test -- --ci", "s2", "2026-10-03"),
                a("npm test", "s2", "2026-10-02"),
                a("git status", "s1", "2026-10-01"),
                a("git status -s", "s1", "2026-10-02"),
                a("git log", "s1", "2026-10-02"),
                a("git status", "s3", "2026-10-04"),
                a("git status", "s3", "2026-10-05"),
            ],
            3,
        );
        let got: Vec<(&str, usize, usize, &str, &str)> = out.iter().map(|s| (s.rule.as_str(), s.count, s.sessions, s.last.as_str(), s.example.as_str())).collect();
        assert_eq!(got, [("Bash(git status:*)", 4, 2, "2026-10-05", "git status"), ("Bash(npm test:*)", 3, 2, "2026-10-03", "npm test -- --ci")]);
    }

    #[test]
    fn environment_from_the_user_patterns() {
        let patterns = Json::parse(r#"{"prod":["-prd","db-prod"],"staging":["-n staging","-STG"]}"#).unwrap();
        let env = |c: &str| environment(&obj([("command", c.into())]), &patterns);
        assert_eq!(env("kubectl rollout restart deploy/gw -n staging"), ("staging".into(), Some("-n staging".into())));
        assert_eq!(env("psql -h DB-PROD -c 'vacuum'"), ("prod".into(), Some("db-prod".into())));
        assert_eq!(env("sqlcmd -S sql-stg"), ("staging".into(), Some("-STG".into())));
        assert_eq!(env("ssh bastion"), ("unknown".into(), None));
        assert_eq!(environment(&obj([("instance", "app-prd".into())]), &patterns).0, "prod");
        assert_eq!(environment(&obj([("command", "ssh x".into())]), &Json::Null).0, "unknown");
    }

    #[test]
    fn quiet_redirections_and_odd_spots() {
        assert_eq!(strip_quiet("ls 2>&1 >/dev/null 2>$NULL > nul"), "ls    ");
        assert_eq!(bash("a || bash"), Risk::Infra);
        assert_eq!(bash("docker psql"), Risk::Infra);
        assert_eq!(bash("(ssh box)"), Risk::Infra);
    }

    #[test]
    fn a_command_is_told_part_by_part() {
        let told = |c: &str| {
            steps(c).items().iter().map(|s| format!("{} {} {}", s.get("risk").str().unwrap(), s.get("what").str().unwrap(), s.get("object").str().unwrap())).collect::<Vec<_>>()
        };
        let cmd = "rm -rf .playwright-mcp && python - <<'EOF'\nimport io\np='a|b'; x = 1 && 2\nEOF\ncargo test page:: 2>&1 | grep -E \"test result|panicked\"; git status --short";
        assert_eq!(told(cmd), ["write delete .playwright-mcp", "write script python", "write test page::", "read search test result|panicked", "read git.status "]);
        assert_eq!(steps(cmd).items()[1].get("lines").num(), Some(2.0), "the here-document's lines, not split into commands");
        assert_eq!(
            told("kubectl --context prod rollout restart deploy/api && kubectl --context prod rollout status deploy/api"),
            ["infra kube.write rollout restart deploy/api", "read kube.read rollout status deploy/api"]
        );
        assert_eq!(told("git -C repo push origin main"), ["infra git.push origin main"]);
        assert_eq!(told(r#"& "C:\tools\deploy.ps1" -Env staging"#), ["write run deploy"]);
        assert_eq!(told("cat <<< 'x' | wc -l"), ["read read x", "read run wc"], "a here-string is no here-document");
    }
}
