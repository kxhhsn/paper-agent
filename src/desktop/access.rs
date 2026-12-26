//! Permission to read the keys of remotes and to use the USB port of a screen.
//!
//! Both are granted by one small file of device rules. Installing it needs an
//! administrator, whom the desktop asks for with its own dialog. On a computer
//! without a desktop the system does it whenever it starts the service.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::paths::Paths;
use crate::settings::bluetooth_address;
use crate::util::{Res, input, service};

/// After the desktop's own rules for power keys and before the seat's.
const RULES: &str = "/etc/udev/rules.d/71-paper-agent.rules";
/// USB vendor of the supported boards: Espressif's own port, whose product
/// depends on what is running.
const CHIP: &str = "303a";

/// What a rule can match: a Bluetooth address, or the name of a receiver
/// without anything that has a meaning in a rule.
fn subject(remote: &str) -> Option<String> {
    match remote.strip_prefix("input:") {
        Some(name) => {
            let safe = |c: char| c.is_alphanumeric() || " .,_-+()".contains(c);
            (!name.is_empty() && name.len() <= 200 && name.chars().all(safe))
                .then(|| format!("ATTRS{{name}}==\"{name}*\""))
        }
        None => bluetooth_address(remote).map(|a| format!("ATTRS{{uniq}}==\"{}\"", a.to_lowercase())),
    }
}

/// The rules for whoever sits at this computer, or for the `owner` of a service.
fn rules(remotes: &[String], owner: Option<u32>) -> String {
    let grant = match owner {
        Some(user) => format!("OWNER=\"{user}\", MODE=\"0660\""),
        None => "TAG+=\"uaccess\"".into(),
    };
    let mut text = String::from(
        "# Installed by Paper Agent. Gives the user at this computer access to an\n\
         # e-paper board on the USB port, and keeps modem software away from it.\n",
    );
    text.push_str(&format!(
        "ACTION!=\"remove\", SUBSYSTEM==\"tty\", ATTRS{{idVendor}}==\"{CHIP}\", {grant}, \
         ENV{{ID_MM_DEVICE_IGNORE}}=\"1\"\n"
    ));
    let mut subjects: Vec<String> = remotes.iter().filter_map(|r| subject(r)).collect();
    subjects.sort();
    subjects.dedup();
    if !subjects.is_empty() {
        text.push_str("\n# Remotes. A power key becomes F24, so that it cannot suspend the computer.\n");
    }
    for subject in subjects {
        text.push_str(&format!(
            "ACTION!=\"remove\", SUBSYSTEM==\"input\", KERNEL==\"event*\", {subject}, {grant}, \
             TAG-=\"power-switch\", ENV{{KEYBOARD_KEY_70066}}=\"f24\", RUN{{builtin}}+=\"keyboard\"\n"
        ));
    }
    text
}

/// Whether the installed rules cover these remotes. A screen on USB that may
/// not be used is noticed when it is there.
pub fn is_installed(remotes: &[String], owner: Option<u32>) -> bool {
    covers(&fs::read_to_string(RULES).unwrap_or_default(), remotes, owner)
}

/// The user this program runs as.
pub fn myself() -> u32 {
    // SAFETY: only asks for a number.
    unsafe { libc::geteuid() }
}

fn covers(installed: &str, remotes: &[String], owner: Option<u32>) -> bool {
    // Rules for a remote that is not used any more do no harm.
    let wanted = |line: &&str| line.contains("SUBSYSTEM==\"input\"");
    rules(remotes, owner).lines().filter(wanted).all(|line| installed.lines().any(|l| l == line))
}

/// Ask for permission. The dialog belongs to the desktop.
pub async fn request(remotes: &[String]) -> Res<()> {
    let Some(program) = crate::paths::program() else { return service("无法确定程序的位置。") };
    let usable = remotes.iter().filter(|r| subject(r).is_some());
    let result = tokio::process::Command::new("pkexec").arg(program).arg("install-rules").args(usable).output().await;
    match result.map(|output| output.status.code()) {
        Ok(Some(0)) => Ok(()),
        Ok(Some(126)) => input("没有授权，设置未改变。"),
        Ok(Some(127)) => service("系统没有弹出授权窗口，请在图形桌面里操作。"),
        Ok(_) => service("授权没有完成，请重试。"),
        Err(_) => service("系统缺少 pkexec（polkit），无法在这里授权。请查看说明文档里的手动步骤。"),
    }
}

/// The same for a service, before the system starts it: the remotes are those
/// in its settings, and the devices belong to its user.
pub fn install_for_service(paths: &Paths, user: &str) -> i32 {
    let Some(owner) = user_id(user) else {
        eprintln!("unknown user {user}");
        return 2;
    };
    let config = fs::read(paths.config()).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
    let remotes = config.as_ref().and_then(|c| c["remotes"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let remotes = remotes.iter().filter_map(|r| r["address"].as_str()).filter(|r| subject(r).is_some());
    write(&rules(&remotes.take(16).map(String::from).collect::<Vec<_>>(), Some(owner)))
}

fn user_id(name: &str) -> Option<u32> {
    let users = fs::read_to_string("/etc/passwd").ok()?;
    let user = users.lines().map(|line| line.split(':').collect::<Vec<_>>()).find(|user| user[0] == name)?;
    user.get(2)?.parse().ok()
}

/// The part that runs as administrator: write the file and apply it.
pub fn install(remotes: &[String]) -> i32 {
    if remotes.len() > 16 || !remotes.iter().all(|r| subject(r).is_some()) {
        return 2;
    }
    write(&rules(remotes, None))
}

fn write(rules: &str) -> i32 {
    if fs::read_to_string(RULES).is_ok_and(|installed| installed == rules) {
        return 0;
    }
    let folder = Path::new(RULES).parent().expect("has a folder");
    if fs::create_dir_all(folder).and_then(|_| fs::write(RULES, rules)).is_err() {
        eprintln!("cannot write {RULES}");
        return 1;
    }
    let udevadm = |arguments: &[&str]| Command::new("udevadm").args(arguments).status().is_ok_and(|s| s.success());
    let done = udevadm(&["control", "--reload"])
        && udevadm(&["trigger", "--action=change", "--subsystem-match=input", "--subsystem-match=tty"]);
    udevadm(&["settle", "--timeout=5"]);
    if done { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(remotes: &[&str]) -> Vec<String> {
        remotes.iter().map(|r| r.to_string()).collect()
    }

    #[test]
    fn rules_name_the_remotes_exactly() {
        assert!(!rules(&[], None).contains("SUBSYSTEM==\"input\""));
        let text = rules(&list(&["AA:BB:CC:DD:EE:FF", "input:2.4G Receiver", "input:x\", RUN+=\"sh"]), None);
        assert!(
            text.contains("ATTRS{uniq}==\"aa:bb:cc:dd:ee:ff\"") && text.contains("ATTRS{name}==\"2.4G Receiver*\"")
        );
        assert!(text.contains("ENV{KEYBOARD_KEY_70066}=\"f24\"") && !text.contains("sh"));
        assert_eq!(install(&list(&["AA:BB; rm -rf /"])), 2);
        assert_eq!(install(&list(&["input:a*\"b"])), 2);
    }

    #[test]
    fn rules_of_version_1_0_are_still_good_for_a_remote() {
        let old = "ACTION!=\"remove\", SUBSYSTEM==\"input\", KERNEL==\"event*\", ATTRS{uniq}==\"aa:bb:cc:dd:ee:ff\", \
                   TAG+=\"uaccess\", TAG-=\"power-switch\", ENV{KEYBOARD_KEY_70066}=\"f24\", RUN{builtin}+=\"keyboard\"\n";
        assert!(covers(old, &list(&["AA:BB:CC:DD:EE:FF"]), None) && covers("", &[], None));
        assert!(!covers(old, &list(&["AA:BB:CC:DD:EE:00"]), None));
        // A service gets nothing from rules for whoever sits at the computer.
        assert!(!covers(old, &list(&["AA:BB:CC:DD:EE:FF"]), Some(999)));
    }

    #[test]
    fn udev_accepts_the_rules() {
        for owner in [None, Some(999)] {
            let file = tempfile::Builder::new().suffix(".rules").tempfile().unwrap();
            fs::write(file.path(), rules(&list(&["AA:BB:CC:DD:EE:FF", "input:2.4G Receiver"]), owner)).unwrap();
            // Older versions have no such check.
            if let Ok(output) = Command::new("udevadm").arg("verify").arg(file.path()).output()
                && !String::from_utf8_lossy(&output.stderr).contains("Unknown command")
            {
                assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            }
        }
    }

    #[test]
    fn the_user_of_a_service_is_found_by_name() {
        assert_eq!((user_id("root"), user_id("nobody-of-that-name")), (Some(0), None));
    }
}
