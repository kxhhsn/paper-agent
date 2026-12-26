//! A tag for the files of the control page, and the icon for Windows.

use std::collections::BTreeSet;
use std::fs;
use std::hash::{DefaultHasher, Hasher};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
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
