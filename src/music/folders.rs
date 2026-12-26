//! Folders to choose the music from: the user's own ones, and drives and shares
//! that are mounted. Hidden ones are left out.

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use percent_encoding::percent_decode_str;
use serde::Serialize;

use super::library::is_song;
use crate::paths;
use crate::util::{Res, input};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Folder {
    name: String,
    path: PathBuf,
}

/// What is in a folder.
#[derive(Debug, PartialEq, Serialize)]
pub struct Listing {
    /// Empty for the places to begin with.
    path: PathBuf,
    /// Where the way up leads, if there is one.
    parent: Option<PathBuf>,
    folders: Vec<Folder>,
    /// Songs that are directly in it.
    songs: usize,
}

/// GNOME mounts shares as `smb-share:server=nas.local,share=music`.
fn title(name: &str) -> String {
    let part = |key: &str| {
        let value = name.split([':', ',']).find_map(|part| part.strip_prefix(key))?;
        Some(percent_decode_str(value).decode_utf8_lossy().into_owned())
    };
    match (part("share="), part("server=").or_else(|| part("host="))) {
        (Some(share), Some(server)) => format!("{share}（{server}）"),
        (None, Some(server)) => server,
        _ => name.to_string(),
    }
}

fn inside(folder: &Path) -> Vec<Folder> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let shown = entries.filter(|entry| !entry.file_name().to_string_lossy().starts_with('.') && entry.path().is_dir());
    let mut folders: Vec<Folder> =
        shown.map(|entry| Folder { name: title(&entry.file_name().to_string_lossy()), path: entry.path() }).collect();
    folders.sort_by_key(|folder| folder.name.to_lowercase());
    folders
}

/// Where one can begin: the folder for music, the user's own one, and what is
/// mounted.
fn places() -> Vec<Folder> {
    let own = |name: &str, path: PathBuf| Folder { name: name.into(), path };
    let mut places = vec![own("音乐", paths::default_music_dir()), own("主文件夹", paths::home())];
    places.retain(|place| place.path.is_dir());
    if cfg!(windows) {
        let drives = ('C'..='Z').map(|letter| format!("{letter}:\\"));
        places.extend(drives.filter(|drive| Path::new(drive).is_dir()).map(|drive| own(&drive, drive.clone().into())));
    } else {
        let user = paths::home().file_name().map(PathBuf::from).unwrap_or_default();
        let mut mounts = vec![Path::new("/media").join(&user), Path::new("/run/media").join(&user)];
        mounts.extend(["/mnt", "/Volumes"].map(PathBuf::from));
        if crate::desktop::is_service() {
            // Its own folder is empty. The music belongs to somebody else.
            mounts.extend(["/srv", "/media", "/home"].map(PathBuf::from));
        }
        mounts.extend(env::var_os("XDG_RUNTIME_DIR").map(|dir| Path::new(&dir).join("gvfs")));
        places.extend(mounts.iter().flat_map(|mount| inside(mount)));
    }
    places
}

/// The folders in one of those places, or the places themselves. Reading a
/// share may take a while.
pub fn list(path: &str) -> Res<Listing> {
    listing(places(), Path::new(path))
}

fn listing(places: Vec<Folder>, path: &Path) -> Res<Listing> {
    if path.as_os_str().is_empty() {
        return Ok(Listing { path: PathBuf::new(), parent: None, folders: places, songs: 0 });
    }
    let straight = !path.components().any(|part| part == Component::ParentDir);
    if !straight || !places.iter().any(|place| path.starts_with(&place.path)) {
        return input("这个位置不在主文件夹或已挂载的磁盘中，请直接填写路径。");
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return input("没有读取这个文件夹的权限，请在系统中允许运行 Paper Agent 的用户读取。");
        }
        Err(_) => return input("无法打开这个文件夹。"),
    };
    let songs = entries.flatten().filter(|entry| is_song(&entry.path())).count();
    let first = places.iter().any(|place| place.path == path);
    let parent = if first { Some(PathBuf::new()) } else { path.parent().map(Path::to_path_buf) };
    Ok(Listing { path: path.into(), parent, folders: inside(path), songs })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_can_be_walked_through() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        for folder in ["b 专辑", "A", ".hidden", "A/深处"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        for file in ["一.mp3", "二.FLAC", "封面.jpg", "A/三.ogg"] {
            fs::write(home.join(file), "").unwrap();
        }
        let places = || vec![Folder { name: "主文件夹".into(), path: home.clone() }];
        let names = |listing: &Listing| listing.folders.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        let start = listing(places(), Path::new("")).unwrap();
        assert_eq!((names(&start), &start.parent), (vec!["主文件夹".to_string()], &None));
        let first = listing(places(), &home).unwrap();
        assert_eq!((names(&first), first.songs), (vec!["A".to_string(), "b 专辑".into()], 2));
        assert_eq!(first.parent, Some(PathBuf::new()), "from here back to the places");
        let deeper = listing(places(), &home.join("A")).unwrap();
        assert_eq!((names(&deeper), deeper.songs, deeper.parent), (vec!["深处".to_string()], 1, Some(home.clone())));
        // Nobody looks around elsewhere.
        for bad in [dir.path().to_path_buf(), home.join(".."), home.join("nothing")] {
            assert!(listing(places(), &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn shares_have_readable_names() {
        assert_eq!(title("smb-share:server=nas.local,share=%E9%9F%B3%E4%B9%90"), "音乐（nas.local）");
        assert_eq!(title("sftp:host=192.168.1.10,user=me"), "192.168.1.10");
        assert_eq!(title("My Music"), "My Music");
    }
}
