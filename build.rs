// The commit the binary is built from, shown in the page's Settings; "unknown" outside a git checkout.
// On Windows (MSVC), the icon too.
fn main() {
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=DAKOR_COMMIT={commit}");
    // A new commit moves HEAD or the branch it points to.
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/refs/heads");

    println!("cargo:rerun-if-changed=public/dakor.ico");
    let target = |k: &str| std::env::var(k).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        let ico = std::fs::read("public/dakor.ico").expect("public/dakor.ico");
        let res = std::path::Path::new(&target("OUT_DIR")).join("dakor.res");
        std::fs::write(&res, icon_res(&ico)).expect("dakor.res");
        // link.exe takes a compiled resource file as an input.
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }
}

/// The .ico as a compiled resource file: one RT_ICON per image, one RT_GROUP_ICON (id 1) listing them.
/// ponytail: what rc.exe or a resource crate would make, for a single icon.
fn icon_res(ico: &[u8]) -> Vec<u8> {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]) as usize;
    let mut res = Vec::new();
    // Resource header with an ordinal type and name: always 32 bytes; data padded to 4.
    let mut entry = |kind: u16, id: u16, flags: u16, data: &[u8]| {
        res.extend((data.len() as u32).to_le_bytes());
        res.extend(32u32.to_le_bytes());
        for w in [0xFFFF, kind, 0xFFFF, id] {
            res.extend(u16::to_le_bytes(w));
        }
        res.extend(0u32.to_le_bytes()); // data version
        res.extend(flags.to_le_bytes());
        res.extend(0u16.to_le_bytes()); // language neutral
        res.extend([0u8; 8]); // version, characteristics
        res.extend(data);
        res.resize(res.len().next_multiple_of(4), 0);
    };
    entry(0, 0, 0, &[]); // a .res file starts with an empty entry
    let count = u16_at(4);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let e = 6 + 16 * i as usize;
        let (len, at) = (u32_at(e + 8), u32_at(e + 12));
        entry(3, i + 1, 0x1010, &ico[at..at + len]);
        group.extend(&ico[e..e + 12]);
        group.extend((i + 1).to_le_bytes());
    }
    entry(14, 1, 0x1030, &group);
    res
}
