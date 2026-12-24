//! Records which GitHub repository this build belongs to, so that a release
//! built by a fork downloads firmware from that fork, and a tag for the files
//! of the control page.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=PAPER_AGENT_REPOSITORY");
    println!("cargo:rerun-if-env-changed=GITHUB_REPOSITORY");
    println!("cargo:rerun-if-changed=build.rs");
    // A missing file would make cargo run this script every time.
    if Path::new(".git/config").exists() {
        println!("cargo:rerun-if-changed=.git/config");
    }
    let repository = env::var("PAPER_AGENT_REPOSITORY")
        .or_else(|_| env::var("GITHUB_REPOSITORY"))
        .ok()
        .filter(|name| name.contains('/'))
        .or_else(origin)
        .unwrap_or_default();
    println!("cargo:rustc-env=PAPER_AGENT_REPOSITORY={repository}");
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rustc-env=PAPER_AGENT_WEB={:016x}", web_tag());
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon/paper-agent.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon/paper-agent.ico");
        resource.set("ProductName", "Paper Agent").set("FileDescription", "Paper Agent");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=no program icon: {e}");
        }
    }
}

/// Changes whenever a file of the control page does.
fn web_tag() -> u64 {
    let files: BTreeSet<_> = fs::read_dir("web").into_iter().flatten().flatten().map(|e| e.path()).collect();
    let mut hash = DefaultHasher::new();
    for file in files {
        hash.write(file.to_string_lossy().as_bytes());
        hash.write(&fs::read(&file).unwrap_or_default());
    }
    hash.finish()
}

fn origin() -> Option<String> {
    let config = fs::read_to_string(".git/config").ok()?;
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line == "[remote \"origin\"]";
        } else if in_origin && line.starts_with("url") {
            let url = line.split_once('=')?.1.trim().trim_end_matches(".git");
            let (_, path) = url.split_once("github.com")?;
            return Some(path.trim_start_matches([':', '/']).to_string());
        }
    }
    None
}
