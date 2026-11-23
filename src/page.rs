//! Checks on the page: colours live in the skin blocks only, every skin keeps text readable,
//! both languages say everything.

use std::collections::HashMap;

const PAGE: &str = include_str!("../public/index.html");

/// Every error the server names has its text in both languages.
#[test]
fn every_server_error_is_in_both_languages() {
    for (_, code) in crate::CODES.iter().chain(&[("", "err.unvalidated")]) {
        assert!(PAGE.matches(&format!("'{code}':")).count() >= 2, "{code} needs an English and a French text");
    }
}
const END_OF_SKINS: &str = "/* ---- end of skins ---- */";

fn style() -> &'static str {
    let open = PAGE.find("<style").unwrap();
    let start = open + PAGE[open..].find('>').unwrap() + 1;
    &PAGE[start..PAGE.find("</style>").unwrap()]
}

#[test]
fn the_page_runs_only_its_own_script_and_styles() {
    // One script and one style block, both carrying the nonce the server replaces.
    assert_eq!(PAGE.matches("<script").count(), 1);
    assert_eq!(PAGE.matches("<style").count(), 1);
    assert!(PAGE.contains("<script nonce=\"__NONCE__\">") && PAGE.contains("<style nonce=\"__NONCE__\">"));
    // No style attribute (the policy refuses it) and nothing loaded from another site.
    assert!(!PAGE.contains(" style=\""), "a style attribute: use a class, or h()'s style through the CSSOM");
    assert!(!PAGE.contains("setAttribute('style'"));
    for far in ["https://fonts.", "src=\"http", "href=\"http", "url(http"] {
        assert!(!PAGE.contains(far), "loaded from another site: {far}");
    }
    let fonts: Vec<&str> = PAGE.match_indices("url(/fonts/").map(|(i, _)| &PAGE[i + 11..i + PAGE[i..].find(')').unwrap()]).collect();
    assert_eq!(fonts.len(), 16);
    for f in fonts {
        assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("public/fonts").join(f).is_file(), "missing font {f}");
    }
}

/// Each skin's variables, the defaults of `:root` filled in.
fn skins() -> Vec<(String, HashMap<String, String>)> {
    let css = &style()[..style().find(END_OF_SKINS).unwrap()];
    let mut out: Vec<(String, HashMap<String, String>)> = Vec::new();
    for block in css.split('}') {
        let Some((head, body)) = block.split_once('{') else { continue };
        let Some(name) = head.rsplit("[data-skin=").next().filter(|_| head.contains("[data-skin=")).map(|n| n.trim().trim_end_matches(']').to_string()) else { continue };
        let mut vars = out.first().map(|(_, v)| v.clone()).unwrap_or_default();
        for decl in body.split(';') {
            if let Some((k, v)) = decl.trim().split_once(':').filter(|(k, _)| k.trim().starts_with("--")) {
                vars.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        out.push((name, vars));
    }
    out
}

fn luminance(hex: &str) -> Option<f64> {
    let h = hex.strip_prefix('#').filter(|h| h.len() == 6)?;
    let c = |i: usize| -> Option<f64> {
        let v = u8::from_str_radix(&h[i..i + 2], 16).ok()? as f64 / 255.0;
        Some(if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })
    };
    Some(0.2126 * c(0)? + 0.7152 * c(2)? + 0.0722 * c(4)?)
}

fn contrast(a: &str, b: &str) -> Option<f64> {
    let (x, y) = (luminance(a)?, luminance(b)?);
    Some((x.max(y) + 0.05) / (x.min(y) + 0.05))
}

#[test]
fn colours_are_written_in_the_skins_only() {
    let rest = &style()[style().find(END_OF_SKINS).unwrap()..];
    for bad in ["#", "rgb(", "rgba(", "hsl("] {
        assert!(!rest.contains(bad), "a colour written in place: {}", &rest[rest.find(bad).unwrap()..][..60.min(rest.len() - rest.find(bad).unwrap())]);
    }
}

#[test]
fn every_skin_keeps_text_readable() {
    // Text colour, background: the pairs the page actually draws text with.
    let pairs = [
        ("--ink", "--paper"),
        ("--ink", "--page"),
        ("--ink", "--sel"),
        ("--ink", "--soft"),
        ("--ink", "--verified"),
        ("--ink", "--badBg"),
        ("--ink", "--ctxBg"),
        ("--text2", "--paper"),
        ("--text2", "--sel"),
        ("--muted", "--paper"),
        ("--muted", "--page"),
        ("--muted", "--panel"),
        ("--muted", "--soft"),
        ("--muted", "--settled"),
        ("--danger", "--paper"),
        ("--danger", "--badBg"),
        ("--green", "--paper"),
        ("--okInk", "--okBg"),
        ("--ctxInk", "--paper"),
        ("--ctxInk", "--ctxBg"),
        ("--screenInk", "--screen"),
        ("--screenInk", "--screenHead"),
        ("--onAccent", "--accent"),
        ("--onRed", "--red"),
        ("--onBlue", "--blue"),
        ("--onOrange", "--orange"),
        ("--onPrimary", "--primary"),
        ("--onStop", "--stop"),
        ("--tape-ink", "--tape-bg"),
    ];
    let all = skins();
    assert_eq!(all.len(), 20, "{:?}", all.iter().map(|s| &s.0).collect::<Vec<_>>());
    let mut failures = Vec::new();
    for (skin, vars) in &all {
        for (fg, bg) in pairs {
            let mut back = vars[bg].as_str();
            if back == "transparent" {
                back = &vars["--page"];
            }
            let ratio = contrast(&vars[fg], back).unwrap_or_else(|| panic!("{skin}: {fg} {} or {bg} {back} is not #rrggbb", vars[fg]));
            if ratio < 4.5 {
                failures.push(format!("{skin}: {fg} on {bg} = {ratio:.2}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The keys of one language of the dictionary.
fn keys(lang: &str) -> Vec<String> {
    let start = PAGE.find(&format!("\n  {lang}: {{")).unwrap();
    let block = &PAGE[start..][..PAGE[start..].find("\n  },").unwrap()];
    let mut out = Vec::new();
    for (i, _) in block.match_indices(": ") {
        if !block[i + 2..].starts_with(['\'', '"']) {
            continue;
        }
        let before = &block[..i];
        let raw = &before[before.rfind([' ', ',', '{', '\n']).unwrap() + 1..];
        // 'Fix: ' and 'Corrige : ' are values that end in a colon: a key is quoted on both sides or not at all.
        if !raw.is_empty() && raw.starts_with('\'') == raw.ends_with('\'') {
            out.push(raw.trim_matches('\'').to_string());
        }
    }
    out.sort();
    out
}

#[test]
fn both_languages_say_everything() {
    let (en, fr) = (keys("en"), keys("fr"));
    assert!(en.len() > 150, "{}", en.len());
    let missing = |a: &[String], b: &[String]| a.iter().filter(|k| !b.contains(k)).cloned().collect::<Vec<_>>();
    assert_eq!(missing(&en, &fr), Vec::<String>::new(), "missing in French");
    assert_eq!(missing(&fr, &en), Vec::<String>::new(), "missing in English");
}

/// The page's script without its dictionary: where no text for the reader should be written.
fn script_outside_the_dictionary() -> String {
    let open = PAGE.find("<script").unwrap();
    let start = PAGE.find("const I18N = {").unwrap();
    let end = start + PAGE[start..].find("\n}\n").unwrap();
    format!("{}{}", &PAGE[open..start], &PAGE[end..])
}

#[test]
fn every_text_asked_for_is_in_the_dictionary() {
    let en = keys("en");
    let script = script_outside_the_dictionary();
    let mut asked = 0;
    for (i, _) in script.match_indices("t('") {
        // `t(`, not `at(` or `split(`.
        if script[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let key = &script[i + 3..][..script[i + 3..].find('\'').unwrap()];
        assert!(en.iter().any(|k| k == key), "t('{key}') has no text in the dictionary");
        asked += 1;
    }
    assert!(asked > 150, "{asked}");
    // The names the page builds a key for: every skin of the stylesheet.
    for (skin, _) in skins() {
        let skin = skin.trim_matches('"');
        assert_eq!(PAGE.matches(&format!("'skin.{skin}':")).count(), 2, "the skin {skin} needs a name in English and in French");
    }
}

/// A word written in the script shows the same in both languages. An accented letter is the sign of one
/// written in French; a language is named in itself.
#[test]
fn no_french_text_is_written_outside_the_dictionary() {
    for line in script_outside_the_dictionary().lines().filter(|l| !l.trim_start().starts_with("//")) {
        let line = line.replace("Français", "");
        assert!(!line.chars().any(|c| c.is_alphabetic() && !c.is_ascii()), "a text outside the dictionary: {}", line.chars().take(160).collect::<String>());
    }
}

#[test]
fn xterm_is_the_frozen_copy_its_readme_lists() {
    // Copied from the npm registry, never edited.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("public/vendor/xterm");
    let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
    let rows: Vec<(&str, &str)> = readme
        .lines()
        .filter_map(|l| {
            let cells: Vec<&str> = l.split('|').map(|c| c.trim().trim_matches('`')).collect();
            (cells.len() > 4 && cells[3].len() == 64).then(|| (cells[1], cells[3]))
        })
        .collect();
    assert_eq!(rows.len(), 5, "{rows:?}");
    for (file, hash) in rows {
        assert_eq!(crate::sys::sha256(&std::fs::read(dir.join(file)).unwrap()), hash, "{file} differs from the copy listed");
    }
}

#[test]
fn the_contrast_check_measures_what_wcag_does() {
    assert!((contrast("#000000", "#FFFFFF").unwrap() - 21.0).abs() < 1e-9);
    assert!((contrast("#777777", "#FFFFFF").unwrap() - 4.48).abs() < 0.01);
}

/// The page's pure helpers (search, the thread in turns), run under node when it is installed: the
/// repository needs no JS tool, so without node this check says it was skipped.
#[test]
fn search_and_the_thread_in_turns_behave() {
    let (start, end) = (PAGE.find("// ---- pure:").unwrap(), PAGE.find("// ---- end pure ----").unwrap());
    let checks = r#"
const assert = (ok, what) => { if (!ok) { console.error('FAILED: ' + what); process.exit(1) } }
assert(matches('eloi cafe', 'Café chez Éloi'), 'accents and case ignored');
assert(matches('chez cafe', 'Café chez Éloi'), 'any order');
assert(!matches('cafe the', 'Café chez Éloi'), 'every word');
assert(matches('  ', 'anything'), 'an empty query finds all');
const tool = (name, target = '', error = false) => ({ kind: 'tool', tool: name, target, error, at: name });
const said = (text) => ({ kind: 'text', text, at: text });
const turns = turnsOf([{ kind: 'resumed', at: '0' }, { kind: 'user', text: 'Ship it', at: '1' }, tool('Read', 'a.rs'), tool('Read', 'b.rs'), said('Looking.'),
  tool('Bash', 'cargo test', true), tool('Edit', 'a.rs'), tool('Bash', 'cargo test'), tool('Bash', 'git commit -m x'), said('Shipped.'), { kind: 'user', text: 'More?', at: '2' }, tool('Grep', 'x'), said('Wait'), tool('Read', 'c.rs')]);
assert(turns.length === 3 && turns[0].resumed && !turns[0].ask, 'a resume opens a turn of its own');
assert(turns[1].reply?.text === 'Shipped.' && turns[1].steps.length === 7, 'the last text is the reply, the rest are steps');
assert(turns[2].reply === null, 'a text followed by more work is not a reply yet');
const b = bilanOf(turns[1].steps);
assert(b.n === 6 && b.files === 1 && b.tests === true && b.commits === 1 && b.failed === 1 && !b.mr, 'a turn sums up: ' + JSON.stringify(b));
const acts = actsOf(turns[1].steps);
assert(acts[0].verb === 'read' && acts[0].more === 1 && acts[1].verb === 'say' && acts[2].verb === 'run' && acts[2].error, 'reads in a row become one: ' + JSON.stringify(acts.map((a) => a.verb)));
assert(JSON.stringify([durationOf(5 * 3600_000 + 60_000), durationOf(12 * 60_000), durationOf(20_000)]) === '[["dur.h",{"h":5,"m":"01"}],["dur.min",{"n":12}],["dur.none",{}]]', 'durations: ' + JSON.stringify(durationOf(5 * 3600_000 + 60_000)));
const now = 1_000_000_000_000, hour = 3600_000;
const board = { snap: {
  sessions: [{ sessionId: 'a', cwd: '/w/zebra', status: 'busy' }, { sessionId: 'b', cwd: '/w/apple', status: 'idle', lastActive: now - hour }, { sessionId: 'c', cwd: '/w/old', status: 'idle', lastActive: now - 4 * hour },
    { sessionId: 'd', cwd: '/w/loop', status: 'busy', watch: { kind: 'loop' } }, { sessionId: 'e', cwd: '/w/hidden', status: 'busy' }, { sessionId: 'f', cwd: '/w/read', status: 'idle', lastActive: now }, { sessionId: 'g', cwd: '/w/term', status: 'waiting' }],
  requests: [{ id: 'r1', session: 'a', env: 'local', kind: 'permission', risk: 'write' }, { id: 'r2', session: 'new', cwd: '/w/fresh', env: 'prod', kind: 'permission', risk: 'infra' }, { id: 'r3', session: 'a', env: 'local', kind: 'question' }, { id: 'r4', session: 'e', env: 'prod', kind: 'permission' }, { id: 'r5', session: 'b', env: 'local', kind: 'permission' }],
  settled: [{ session: 'a', cwd: '/w/zebra' }, { session: 'gone', cwd: '/w/gone' }], done: [{ session: 'f' }, { session: 'a' }],
  fleet: { groups: [{ id: 'g1', name: 'Team' }], members: { a: 'g1', new: 'g1' }, stopped: [], names: { b: 'Apple pie' } }, terms: [{ id: 't1', name: 'starting', cwd: '/w/s' }, { id: 't2', session: 'a' }],
}, ignored: new Set(['e']), pending: new Map([['r5', { session: 'b' }]]), lang: 'en', now };
const L = readLists(board);
assert(L.waiting.map((r) => r.id).join() === 'r2,r1', 'a hot environment first, one request per session, none of an ignored or an answered one: ' + L.waiting.map((r) => r.id));
assert(L.settled.map((r) => r.session).join() === 'gone' && L.done.map((d) => d.session).join() === 'f', 'settled and to read give way to a request');
assert(L.terminalWaits[0].sessionId === 'g' && L.watch[0].sessionId === 'd' && L.working.length === 0 && L.idle.map((s) => s.sessionId).join() === 'b' && L.asleep[0].sessionId === 'c' && L.ignored[0].sessionId === 'e', 'the other lists: ' + JSON.stringify(Object.fromEntries(Object.entries(L).map(([k, v]) => [k, v.length]))));
assert(readLists({ ...board, pending: new Map([['read:f', {}]]) }).done.length === 0 && readLists({ ...board, now: now + 3 * hour }).asleep.length === 2, 'a turn read leaves the list; three hours idle is asleep');
assert(membersOf('g1', L, board).map(([id]) => id).join() === 'new,a' && membersOf('', L, board).map(([id]) => id).join() === 'b,gone,d,f,term:t1,g', 'a group by name, the asleep and the ignored left out: ' + membersOf('', L, board).map(([id, s]) => id + '=' + nameIn(board.snap, s)));
const lineOf = (id, answer) => stateOf(id, sessionIn(board.snap, id), L, answer);
assert(lineOf('new') === 'infra' && lineOf('a') === 'wait' && lineOf('g') === 'wait' && lineOf('d') === 'watch' && lineOf('f') === 'read' && lineOf('gone') === 'settled' && lineOf('b') === 'idle' && lineOf('term:t1') === 'starting' && lineOf('a', { label: 'allow' }) === 'decided', 'the state of a line: ' + ['new', 'a', 'g', 'd', 'f', 'gone', 'b', 'term:t1'].map((id) => lineOf(id)));
assert(stateOf('f', { status: 'idle' }, { ...L, done: [{ session: 'f', failed: true }] }) === 'failed' && stateOf('z', { status: 'busy' }, L) === 'work', 'a failed turn, a session at work');
assert(watchKind({ status: 'busy', usage: { context: { percent: 95 } } }) === 'context' && watchKind({ status: 'idle', usage: { context: { percent: 95 } } }) === null && watchKind({ status: 'busy', watch: { kind: 'stall' } }) === 'stall' && contextLeft({ usage: { context: { percent: 95.4 } } }) === 5 && contextLeft({}) === null, 'what makes a session one to watch');
const at = Date.parse('2026-01-05T10:00:00Z'), thread = [{ kind: 'user', text: 'First', at: '2026-01-05T09:00:00Z' }, { kind: 'text', text: 'Ok', at: '2026-01-05T09:00:05Z' }, { kind: 'user', text: 'typed before. Ship it', at: '2026-01-05T10:00:02Z' }];
assert(unechoed([{ text: 'Ship it', at }, { text: 'Not there yet', at }, { text: 'First', at }, { text: 'Long ago', at: Date.parse('2026-01-05T08:00:00Z') }], thread).map((m) => m.text).join() === 'Not there yet,First', 'a message shows until the thread has it; an older turn with the same text is not it; one older than the thread is gone');
assert(unechoed([{ text: 'Hello', at }], []).length === 1, 'an empty thread hides nothing');
assert(hashOf('') === 7 && hashOf('shop') === hashOf('shop') && hashOf('shop') !== hashOf('shoq') && hashOf('a'.repeat(200)) >= 0, 'the hash of a name');
assert(mcpName('mcp__plugin_browser_browser__page_click') === 'browser · page click' && mcpName('mcp__claude_ai_Team_Docs__batch') === 'Team Docs · batch' && mcpName('mcp__tracker__create_issue') === 'tracker · create issue', 'MCP names: ' + mcpName('mcp__plugin_browser_browser__page_click'));
assert(verbOf({ tool: 'mcp__tracker__create_issue' }) === 'tool' && verbOf({ tool: 'Artifact', artifact: 'u' }) === 'artifact', 'verbs');
const links = linksOf('See https://example.com/a?b=1. Or [the MR](https://git.example/x/-/merge_requests/8), mailto:me@example.com and javascript:alert(1) or (http://x.example/y).');
assert(JSON.stringify(links.filter((p) => p.url).map((p) => [p.label, p.url])) === JSON.stringify([['https://example.com/a?b=1', 'https://example.com/a?b=1'], ['the MR', 'https://git.example/x/-/merge_requests/8'], ['mailto:me@example.com', 'mailto:me@example.com'], ['http://x.example/y', 'http://x.example/y']]), 'links: ' + JSON.stringify(links));
assert(links.join === undefined || links.filter((p) => typeof p === 'string').join('').includes('javascript:alert(1)'), 'a javascript: link stays text');
assert(seasonOf(2026, 10, 19) === null && seasonOf(2026, 10, 31) === 'halloween' && seasonOf(2026, 11, 2) === 'halloween' && seasonOf(2026, 11, 3) === null, 'Halloween from 20 October to 2 November');
assert(seasonOf(2026, 12, 1) === 'noel' && seasonOf(2026, 12, 26) === 'noel' && seasonOf(2026, 12, 27) === 'fete' && seasonOf(2027, 1, 3) === 'fete' && seasonOf(2027, 1, 4) === null, 'Christmas, then New Year');
assert(JSON.stringify([easterOf(2026), easterOf(2027), easterOf(2030)]) === '[[4,5],[3,28],[4,21]]', 'Easter: ' + JSON.stringify(easterOf(2026)));
assert(seasonOf(2027, 3, 21) === 'printemps' && seasonOf(2027, 3, 22) === 'paques' && seasonOf(2027, 3, 29) === 'paques' && seasonOf(2027, 3, 30) === 'printemps', 'Easter week, inside spring');
assert(seasonOf(2026, 3, 19) === null && seasonOf(2026, 6, 20) === 'printemps' && seasonOf(2026, 6, 21) === 'ete' && seasonOf(2026, 8, 31) === 'ete' && seasonOf(2026, 9, 1) === null, 'spring and summer');
assert(initialsOf('Board v2') === 'BV' && initialsOf('') === '?' && initialsOf('été 2026') === 'É2', 'initials');
assert(/^[\p{L}\p{N}?]+$/u.test(initialsOf('<img src=x onerror=alert(1)>')), 'initials carry no markup, the avatar is drawn with them');
assert(rel('/w/shop/src/cart.rs', '/w/shop') === 'src/cart.rs' && rel('C:\\w\\shop\\src\\cart.rs', 'C:\\w\\shop') === 'src/cart.rs' && rel('/elsewhere/x.rs', '/w/shop') === '/elsewhere/x.rs', 'files named from the folder: ' + rel('C:\\w\\shop\\src\\cart.rs', 'C:\\w\\shop'));
assert(short('cat /etc/nginx/sites/default', '/w/shop') === 'cat …/sites/default' && short('ls /w/shop/src', '/w/shop') === 'ls ./src', 'paths made short: ' + short('ls /w/shop/src', '/w/shop'));
const plan = { question: 'Ship?', options: [{ label: 'Go' }, { label: 'Not yet' }] };
assert(JSON.stringify(planLaunch(plan)) === '{"action":"answer","answers":{"Ship?":"Go"}}' && planLaunch({ question: 'Ship?' }).answers['Ship?'] === 'GO', 'a plan is launched with its GO option');
assert(planRevise(plan, '').answers['Ship?'] === 'Not yet' && planRevise({ question: 'Ship?' }, '').action === 'deny' && planRevise(plan, 'smaller').text === 'smaller', 'a plan revised');
assert(JSON.stringify(questionAnswer([{ question: 'A' }, { question: 'B' }], [['x', 'y'], ['z']], '')) === '{"action":"answer","answers":{"A":"x, y","B":"z"}}', 'options picked, joined');
assert(questionAnswer([{ question: 'A' }, { question: 'B' }], [['x'], []], '') === null && questionAnswer([{ question: 'A' }], [[]], 'free').text === 'free', 'an unanswered question waits; a free answer goes');
console.log('pure helpers ok');
"#;
    let script = format!("{}\n{checks}", &PAGE[start..end]);
    match std::process::Command::new("node").args(["-e", &script]).output() {
        Ok(out) => assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        Err(_) => eprintln!("node not found: the page's pure helpers were not run"),
    }
}

/// The page's whole script compiles (not run), under node when it is installed: a syntax error there
/// leaves a blank page that no other check sees.
#[test]
fn the_page_script_compiles() {
    use std::io::Write;
    let open = r#"<script nonce="__NONCE__">"#;
    let start = PAGE.find(open).unwrap() + open.len();
    let script = &PAGE[start..start + PAGE[start..].find("</script>").unwrap()];
    let child = std::process::Command::new("node")
        .args(["-e", "new (require('vm').Script)(require('fs').readFileSync(0, 'utf8'), { filename: 'index.html' })"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else { return eprintln!("node not found: the page's script was not compiled") };
    child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
