//! Music files on this computer and their lyrics.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, UNIX_EPOCH};

use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE};
use parking_lot::Mutex;
use unicode_normalization::UnicodeNormalization;

use crate::audio::decode::{Tags, tags};
use crate::paths;
use crate::sound;
use crate::util;

const EXTENSIONS: [&str; 9] = ["mp3", "flac", "wav", "ogg", "opus", "m4a", "aac", "wma", "ape"];
const MAX_DEPTH: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalTrack {
    pub path: PathBuf,
    pub id: String,
    /// File name without its extension.
    pub stem: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub seconds: u32,
    /// Names reduced to letters and digits, for searching.
    key: String,
    order: String,
}

impl LocalTrack {
    /// From the tags inside the file, or from its name if it has none.
    fn new(path: PathBuf, tags: Option<&Tags>) -> Self {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let (mut title, mut artist) = track_names(&stem);
        let mut tags = tags.cloned().unwrap_or_default();
        restore_order([&mut tags.title, &mut tags.artist, &mut tags.album]);
        for text in [&mut tags.title, &mut tags.artist, &mut tags.album] {
            if is_destroyed(text) {
                text.clear();
            }
        }
        if !tags.title.is_empty() {
            title = tags.title;
            if !tags.artist.is_empty() {
                artist = tags.artist;
            }
        }
        let text = path.to_string_lossy();
        Self {
            id: util::sha256_hex(text.as_bytes())[..24].to_string(),
            key: format!("{} {}", normalize(&stem), normalize(&format!("{artist}{title}{}", tags.album))),
            order: order(&path),
            album: tags.album,
            seconds: tags.seconds,
            title,
            artist,
            stem,
            path,
        }
    }
}

/// Whether a program that did not know the characters has written question
/// marks instead, or something that is no text. The name of the file is
/// better than that.
fn is_destroyed(text: &str) -> bool {
    // The third is the first with its bytes in the wrong order.
    let strange = |c: char| matches!(c, '\u{fffd}' | '\u{e000}'..='\u{f8ff}' | '\u{fdff}') || c.is_control();
    text.contains("??") || text.contains(strange)
}

/// How well the characters go together in the name of a song, for a listener
/// of Chinese music.
fn plausibility(text: &str) -> i32 {
    let value = |c: char| {
        if c.is_ascii() {
            return if c.is_ascii_control() { -2 } else { 1 };
        }
        let mut place = [0; 4];
        let encoded = c.encode_utf8(&mut place);
        // The place in the Chinese standard tells common characters from others.
        match GB18030.encode(encoded).0.as_ref() {
            [0xb0..=0xd7, 0xa1..=0xff] => 2,
            [0xa1..=0xa9 | 0xd8..=0xf7, 0xa1..=0xff] => 1,
            _ if matches!(c, '가'..='힣' | '\u{c0}'..='\u{52f}') => 1,
            _ if matches!(c, '\u{4e00}'..='\u{9fff}') => -1,
            _ => -2,
        }
    };
    text.chars().map(value).sum()
}

/// Some programs write both bytes of every character in the wrong order.
/// “越来越好” then reads “認敧認絙”.
fn restore_order(names: [&mut String; 3]) {
    let swap = |text: &str| String::from_utf16(&text.encode_utf16().map(u16::swap_bytes).collect::<Vec<_>>()).ok();
    let gain = |text: &str| {
        let other = swap(text).filter(|_| !text.is_ascii())?;
        Some((plausibility(&other) - plausibility(text), other))
    };
    // One rare character alone proves nothing.
    let common = |text: &str| {
        let best: i32 = text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        plausibility(text) * 4 >= best * 3
    };
    let sure =
        |text: &str| gain(text).is_some_and(|(gain, other)| gain * 2 > text.chars().count() as i32 && common(&other));
    if !names.iter().any(|text| sure(text)) {
        return;
    }
    // One program wrote all of them.
    for text in names {
        if let Some((0.., other)) = gain(text) {
            *text = other;
        }
    }
}

/// Folders and files the way a reader of Chinese looks them up: by sound.
fn order(path: &Path) -> String {
    let part = |c: std::path::Component| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        format!("{}\u{1}{name}", sound::latin(&name))
    };
    path.components().map(part).collect::<Vec<_>>().join("\u{2}")
}

/// Letters and digits in lower case.
pub fn normalize(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Like [`normalize`], with full-width and compatibility forms unified.
pub fn music_name(text: &str) -> String {
    normalize(&text.nfkc().collect::<String>())
}

/// Title and artist from the usual “artist - title” file name.
pub fn track_names(stem: &str) -> (String, String) {
    if let Some((artist, title)) = stem.split_once(['-', '－', '–', '—']) {
        let (artist, title) = (artist.trim_end(), title.trim_start());
        if !artist.is_empty() && !title.is_empty() {
            return (title.to_string(), artist.to_string());
        }
    }
    (stem.to_string(), String::new())
}

pub(super) fn is_song(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    EXTENSIONS.contains(&extension.as_str())
}

/// Music files below a folder with the time of their last change.
fn scan(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    let mut folders = vec![(dir.to_path_buf(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                if depth < MAX_DEPTH {
                    folders.push((path, depth + 1));
                }
                continue;
            }
            if is_song(&path)
                && let Ok(data) = fs::metadata(&path)
                && data.is_file()
            {
                let changed = data.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
                found.push((path, changed.map_or(0, |d| d.as_secs())));
            }
        }
    }
    found
}

/// Tags of files, with the time of the change they belong to.
type Known = HashMap<PathBuf, (u64, Tags)>;

/// Raised when tags are read in another way, so that all files are read again.
const READER: u32 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
struct Cache<T> {
    reader: u32,
    files: T,
}

pub struct Library {
    dir: Mutex<PathBuf>,
    tracks: Mutex<(Arc<Vec<LocalTrack>>, Option<Instant>)>,
    /// Kept in a file, because reading thousands of songs takes a while.
    known: Mutex<Option<Known>>,
    /// Files of the last scan whose tags are not known yet.
    unread: Mutex<Vec<(PathBuf, u64)>>,
    cache: Option<PathBuf>,
}

impl Library {
    pub fn new(dir: &str, cache: Option<PathBuf>) -> Self {
        Self {
            dir: Mutex::new(paths::expand(dir)),
            tracks: Mutex::default(),
            known: Mutex::new(None),
            unread: Mutex::default(),
            cache,
        }
    }

    /// Point to another folder. Returns whether it changed.
    pub fn set_dir(&self, dir: &str) -> bool {
        let dir = paths::expand(dir);
        let mut current = self.dir.lock();
        if *current == dir {
            return false;
        }
        *current = dir;
        *self.tracks.lock() = Default::default();
        true
    }

    pub fn has_folder(&self) -> bool {
        self.dir.lock().is_dir()
    }

    /// The list of the last scan.
    pub fn tracks(&self) -> Arc<Vec<LocalTrack>> {
        self.tracks.lock().0.clone()
    }

    pub fn age(&self) -> Option<std::time::Duration> {
        self.tracks.lock().1.map(|t| t.elapsed())
    }

    fn with_known<T>(&self, work: impl FnOnce(&mut Known) -> T) -> T {
        let read = || {
            let raw = fs::read(self.cache.as_ref()?).ok()?;
            let cache: Cache<Known> = serde_json::from_slice(&raw).ok()?;
            (cache.reader == READER).then_some(cache.files)
        };
        work(self.known.lock().get_or_insert_with(|| read().unwrap_or_default()))
    }

    /// Read the folder again. Returns whether the list changed. Blocking.
    pub fn refresh(&self) -> bool {
        let dir = self.dir.lock().clone();
        let files = scan(&dir);
        let mut found: Vec<LocalTrack> = self.with_known(|known| {
            let tags = |path: &PathBuf, at: u64| known.get(path).filter(|(time, _)| *time == at).map(|(_, tags)| tags);
            files.iter().map(|(path, at)| LocalTrack::new(path.clone(), tags(path, *at))).collect()
        });
        found.sort_by(|a, b| a.order.cmp(&b.order));
        let unread = self.with_known(|known| {
            let missing = |(path, at): &(PathBuf, u64)| known.get(path).is_none_or(|(time, _)| time != at);
            files.into_iter().filter(missing).collect()
        });
        let mut slot = self.tracks.lock();
        if *self.dir.lock() != dir {
            return false;
        }
        *self.unread.lock() = unread;
        let changed = *slot.0 != found;
        if changed {
            slot.0 = Arc::new(found);
        }
        slot.1 = Some(Instant::now());
        changed
    }

    /// Read the tags of files that are new. Returns whether there were any.
    /// Blocking, and slow for a new folder.
    pub fn read_tags(&self) -> bool {
        let new = std::mem::take(&mut *self.unread.lock());
        if new.is_empty() {
            return false;
        }
        let read: Vec<(PathBuf, (u64, Tags))> =
            new.into_iter().map(|(path, at)| (path.clone(), (at, tags(&path).unwrap_or_default()))).collect();
        let dir = self.dir.lock().clone();
        self.with_known(|known| {
            // Forget files that are gone, but not those of a folder that is
            // only unplugged at the moment.
            known.retain(|path, _| !path.starts_with(&dir) || path.is_file());
            known.extend(read);
            if let Some(cache) = &self.cache
                && let Ok(text) = serde_json::to_vec(&Cache { reader: READER, files: &*known })
                && let Err(e) = util::write_private(cache, &text)
            {
                log::warn!("无法保存歌曲信息：{e}");
            }
        });
        true
    }

    pub fn find(&self, query: &str) -> Vec<LocalTrack> {
        let tracks = self.tracks();
        let query = query.trim();
        let found = search(&tracks, query);
        if !found.is_empty() || query.is_empty() {
            return found;
        }
        let found = spoken_title(&tracks, query);
        if !found.is_empty() {
            return found;
        }
        let found = similar(&tracks, query);
        if found.is_empty() { spelled(&tracks, query) } else { found }
    }
}

/// Names typed with Latin letters: `xiaye`, or just `xy`, for 夏夜.
fn spelled(tracks: &[LocalTrack], query: &str) -> Vec<LocalTrack> {
    let typed = sound::latin(query);
    if !query.is_ascii() || typed.len() < 2 {
        return Vec::new();
    }
    let fits = |name: &str| {
        !name.is_ascii() && (sound::latin(name).contains(&typed) || sound::initials(name).starts_with(&typed))
    };
    tracks.iter().filter(|t| fits(&t.title) || fits(&t.artist)).cloned().collect()
}

/// Match a request against the names, best match first.
fn search(tracks: &[LocalTrack], query: &str) -> Vec<LocalTrack> {
    let keys = |parts: &mut dyn Iterator<Item = &str>| -> Vec<String> {
        parts.map(normalize).filter(|w| !w.is_empty()).collect()
    };
    let words = keys(&mut query.split_whitespace());
    let combined = normalize(query);
    if !query.is_empty() && combined.is_empty() {
        return Vec::new();
    }
    let possessive = keys(&mut query.split('的'));
    let mut found: Vec<LocalTrack> = tracks
        .iter()
        .filter(|t| {
            combined.is_empty()
                || t.key.contains(&combined)
                || words.iter().all(|w| t.key.contains(w))
                || (possessive.len() > 1 && possessive.iter().all(|w| t.key.contains(w)))
        })
        .cloned()
        .collect();
    // Recognition may mishear the artist. If the whole request matches
    // nothing, look for the title alone.
    if found.is_empty()
        && possessive.len() > 1
        && possessive[possessive.len() - 1].chars().count() >= 2
        && let Some((_, title)) = query.rsplit_once('的')
    {
        return search(tracks, title);
    }
    if !combined.is_empty() {
        let exact = |t: &LocalTrack| normalize(&t.title) == combined || normalize(&t.stem) == combined;
        found.sort_by_cached_key(|t| !exact(t));
    }
    found
}

/// Tracks whose title appears inside a longer request.
fn spoken_title(tracks: &[LocalTrack], utterance: &str) -> Vec<LocalTrack> {
    let utterance = utterance.to_lowercase();
    let titled: Vec<(usize, &LocalTrack)> = tracks
        .iter()
        .filter_map(|t| {
            let title = bare(&t.title);
            let length = title.chars().count();
            (length >= 2 && utterance.contains(&title.to_lowercase())).then_some((length, t))
        })
        .collect();
    let longest = titled.iter().map(|(n, _)| *n).max().unwrap_or(0);
    titled.into_iter().filter(|(n, _)| *n == longest).map(|(_, t)| t.clone()).collect()
}

/// A title without remarks in brackets.
pub fn bare(title: &str) -> &str {
    let name = title.split(['（', '(', '[', '【', '《']).next().unwrap_or("").trim();
    if name.is_empty() { title.trim() } else { name }
}

/// The same for every version of a song.
pub fn plain_title(title: &str) -> String {
    normalize(bare(title))
}

/// Tracks that sound like the request.
fn similar(tracks: &[LocalTrack], query: &str) -> Vec<LocalTrack> {
    let (artist, title) = query.rsplit_once('的').unwrap_or(("", query));
    let by_title = |title: &str| -> Vec<LocalTrack> {
        tracks.iter().filter(|t| sound::alike(bare(&t.title), title)).cloned().collect()
    };
    let found = by_title(title);
    if artist.is_empty() || found.is_empty() {
        let artists: Vec<LocalTrack> = tracks.iter().filter(|t| sound::alike(&t.artist, query)).cloned().collect();
        return if found.is_empty() { artists } else { found };
    }
    let both: Vec<LocalTrack> = found.iter().filter(|t| sound::alike(&t.artist, artist)).cloned().collect();
    if both.is_empty() { found } else { both }
}

/// A lyric line and the second it starts at.
pub type Lyrics = Vec<(f64, String)>;

pub fn read_lyrics(track: &Path) -> Lyrics {
    let raw = ["lrc", "LRC"].iter().find_map(|e| fs::read(track.with_extension(e)).ok());
    raw.filter(|r| r.len() < 2_000_000).map(|r| parse_lyrics(&decode(&r).unwrap_or_default())).unwrap_or_default()
}

fn decode(raw: &[u8]) -> Option<String> {
    let strict = |encoding: &'static Encoding, raw: &[u8]| {
        encoding.decode_without_bom_handling_and_without_replacement(raw).map(|t| t.into_owned())
    };
    match raw {
        [0xff, 0xfe, rest @ ..] => strict(UTF_16LE, rest),
        [0xfe, 0xff, rest @ ..] => strict(UTF_16BE, rest),
        [0xef, 0xbb, 0xbf, rest @ ..] => strict(UTF_8, rest),
        _ => strict(UTF_8, raw).or_else(|| strict(GB18030, raw)),
    }
}

fn parse_lyrics(text: &str) -> Lyrics {
    let mut offset = 0.0;
    let mut lines = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("[offset:").and_then(|v| v.strip_suffix(']'))
            && let Ok(value) = value.trim_start_matches('+').parse::<i64>()
        {
            offset = value as f64 / 1000.0;
            continue;
        }
        // Several time stamps may share one line, also in the middle of it.
        let mut stamps = Vec::new();
        let mut words = String::new();
        let mut rest = line;
        while let Some(open) = rest.find('[') {
            words.push_str(&rest[..open]);
            let tail = &rest[open + 1..];
            match tail.split_once(']').and_then(|(inside, after)| Some((stamp(inside)?, after))) {
                Some((time, after)) => {
                    stamps.push(time);
                    rest = after;
                }
                None => {
                    words.push('[');
                    rest = tail;
                }
            }
        }
        words.push_str(rest);
        let words = words.trim();
        lines.extend(stamps.into_iter().map(|t| (t, words.to_string())));
    }
    for line in &mut lines {
        line.0 = f64::max(0.0, line.0 + offset);
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    lines
}

/// `mm:ss`, `mm:ss.xx` or `mm:ss:xx`.
fn stamp(text: &str) -> Option<f64> {
    let digits = |s: &str, min: usize, max: usize| {
        ((min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok())?
    };
    let (minutes, rest) = text.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, "0"));
    let scale = 10f64.powi(fraction.len() as i32);
    Some(digits(minutes, 1, 3)? as f64 * 60.0 + digits(seconds, 2, 2)? as f64 + digits(fraction, 1, 3)? as f64 / scale)
}

/// Index of the line being sung at `position`.
pub fn current_line(lyrics: &Lyrics, position: f64) -> Option<usize> {
    lyrics.partition_point(|(time, _)| *time <= position).checked_sub(1)
}

/// Four lines around the current one, which is marked.
pub fn visible_lines(lyrics: &Lyrics, current: Option<usize>) -> Vec<(String, bool)> {
    let first = current.map_or(0, |i| i.saturating_sub(1)).min(lyrics.len().saturating_sub(4));
    lyrics
        .iter()
        .enumerate()
        .skip(first)
        .take(4)
        .map(|(i, (_, text))| (text.clone(), Some(i) == current && !text.is_empty()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(names: &[&str]) -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        for name in names {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let library = Library::new(&dir.path().to_string_lossy(), None);
        library.refresh();
        (dir, library)
    }

    fn titles(found: Vec<LocalTrack>) -> Vec<String> {
        found.into_iter().map(|t| t.stem).collect()
    }

    #[test]
    fn destroyed_tags_do_not_hide_the_file_name() {
        let tags = |title: &str, artist: &str| Tags {
            title: title.into(),
            artist: artist.into(),
            album: "????????".into(),
            seconds: 200,
        };
        let track = LocalTrack::new("/m/周杰伦 - 晴天.mp3".into(), Some(&tags("????", "??;???")));
        assert_eq!((track.title.as_str(), track.artist.as_str(), track.album.as_str()), ("晴天", "周杰伦", ""));
        assert_eq!(track.seconds, 200);
        let track = LocalTrack::new("/m/x.mp3".into(), Some(&tags("Who Are You?", "What?!")));
        assert_eq!((track.title.as_str(), track.artist.as_str()), ("Who Are You?", "What?!"));
        assert!(is_destroyed("\u{fffd}a") && !is_destroyed("") && !is_destroyed("?"));
        assert!(is_destroyed("?? (Live)") && is_destroyed("\u{ea81}"));
    }

    #[test]
    fn names_with_swapped_bytes_are_restored() {
        // As they were found in a real library.
        for (title, artist, right) in [
            ("認敧認絙", "譛噹\u{f182}", ("越来越好", "宋祖英")),
            ("\u{ea81}ㅵ葶獔厐", "纂\u{ed70}⼀䐀椀爀琀礀", ("自由的味道", "艾热/Dirty")),
            ("\u{216e}\u{1162}\u{d4e}\u{216e}祙", "譫\u{ea96}", ("渡我不渡她", "残雪")),
            ("\u{f360}녢녢⠀㑏余⤀", "讄瑚", ("想抱抱(伴奏)", "")),
        ] {
            let mut names = [title.to_string(), artist.to_string(), String::new()];
            let [a, b, c] = &mut names;
            restore_order([a, b, c]);
            assert_eq!(names[0], right.0);
            assert!(right.1.is_empty() || names[1] == right.1, "{names:?}");
        }
        // Everything else stays as it is, in any language.
        for right in [
            "晴天",
            "認識你真好",
            "鄧麗君",
            "Dirty",
            "サクラ色",
            "사랑해요",
            "Ça plane pour moi",
            "Группа крови",
            "囍",
            "靁",
        ] {
            let mut names = [right.to_string(), "周杰伦".to_string(), String::new()];
            let [a, b, c] = &mut names;
            restore_order([a, b, c]);
            assert_eq!(names[0], right);
        }
    }

    #[test]
    fn files_are_listed_by_sound() {
        let mut names = ["/m/周/1.mp3", "/m/阿桑/b.mp3", "/m/阿桑/2 a.mp3", "/m/Beyond/x.mp3", "/m/李健/a.mp3"];
        names.sort_by_key(|n| order(Path::new(n)));
        assert_eq!(names, ["/m/阿桑/2 a.mp3", "/m/阿桑/b.mp3", "/m/Beyond/x.mp3", "/m/李健/a.mp3", "/m/周/1.mp3"]);
    }

    #[test]
    fn requests_find_files() {
        let (_dir, l) = library(&[
            "周杰伦-晴天.mp3",
            "周杰伦-七里香.flac",
            "sub/罗大佑 - 童年.ogg",
            "Honor.MP3",
            "note.txt",
            "晴天娃娃.wav",
        ]);
        assert_eq!(l.tracks().len(), 5);
        assert_eq!(titles(l.find("晴天"))[..], ["周杰伦-晴天", "晴天娃娃"]);
        assert_eq!(titles(l.find("周杰伦 七里香")), ["周杰伦-七里香"]);
        assert_eq!(titles(l.find("周杰伦的晴天")), ["周杰伦-晴天"]);
        assert_eq!(titles(l.find("罗大佐的童年")), ["罗大佑 - 童年"]);
        assert_eq!(titles(l.find("我想听一下童年这首")), ["罗大佑 - 童年"]);
        assert_eq!(titles(l.find("honor")), ["Honor"]);
        assert_eq!(titles(l.find("周杰轮的秦天")), ["周杰伦-晴天"], "misheard");
        assert_eq!(titles(l.find("罗大右")), ["罗大佑 - 童年"], "misheard");
        assert_eq!(titles(l.find("tongnian")), ["罗大佑 - 童年"], "typed");
        assert_eq!(titles(l.find("ldy")), ["罗大佑 - 童年"], "typed");
        assert!(l.find("没有的歌").is_empty() && l.find("。。").is_empty());
        assert_eq!(l.find("").len(), 5);
    }

    #[test]
    fn tags_replace_the_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        fs::create_dir(&music).unwrap();
        let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
        // An MP3 file with old Chinese tags, which claim to be Latin.
        let frame = |id: &[u8], text: &str| {
            let (text, ..) = GB18030.encode(text);
            [id, &(text.len() as u32 + 1).to_be_bytes(), &[0, 0, 0], &text].concat()
        };
        let frames = [frame(b"TIT2", "晴天"), frame(b"TPE1", "周杰伦"), frame(b"TALB", "叶惠美")].concat();
        let sound = fs::read(media.join("tone.mp3")).unwrap();
        let start = sound.windows(2).position(|w| w[0] == 0xff && w[1] >= 0xe0).unwrap();
        let file = [&b"ID3\x03\0\0\0\0\0"[..], &[frames.len() as u8], &frames, &sound[start..]].concat();
        assert!(frames.len() < 128, "the length is written in seven bits");
        fs::write(music.join("01 track.mp3"), file).unwrap();
        let cache = dir.path().join("library.json");
        let l = Library::new(&music.to_string_lossy(), Some(cache.clone()));
        l.refresh();
        assert_eq!(l.tracks()[0].title, "01 track");
        assert!(l.read_tags());
        assert!(l.refresh());
        assert!(!l.read_tags());
        let track = l.tracks()[0].clone();
        assert_eq!((track.title.as_str(), track.artist.as_str(), track.album.as_str()), ("晴天", "周杰伦", "叶惠美"));
        assert_eq!(titles(l.find("周杰伦的晴天")), ["01 track"]);
        // The next start knows it without reading the file.
        let again = Library::new(&music.to_string_lossy(), Some(cache.clone()));
        again.refresh();
        assert_eq!(again.tracks()[0].title, "晴天");
        assert!(!again.read_tags());
        // What an older version of this program read is not used any more.
        let kept = fs::read_to_string(&cache).unwrap();
        for older in [kept.replace("\"reader\":2", "\"reader\":1"), "{\"/m/a.mp3\":[1,{}]}".to_string()] {
            assert_ne!(older, kept);
            fs::write(&cache, older).unwrap();
            let again = Library::new(&music.to_string_lossy(), Some(cache.clone()));
            again.refresh();
            assert!(again.read_tags());
        }
    }

    #[test]
    fn a_rescan_reports_changes() {
        let (dir, l) = library(&["a.mp3"]);
        assert!(!l.refresh());
        fs::write(dir.path().join("b.mp3"), b"x").unwrap();
        assert!(l.refresh() && l.tracks().len() == 2);
        assert!(l.set_dir("/nonexistent") && !l.refresh() && l.tracks().is_empty());
    }

    #[test]
    fn lyrics_formats() {
        let text = "[ti:x]\n[offset:+500]\n[00:10.50][01:00:5]重复\n[00:20]第二 [x] 句\n无时间";
        let lines = parse_lyrics(text);
        assert_eq!(lines, vec![(11.0, "重复".into()), (20.5, "第二 [x] 句".into()), (61.0, "重复".into())]);
        assert_eq!(current_line(&lines, 5.0), None);
        assert_eq!(current_line(&lines, 20.5), Some(1));
        let shown = visible_lines(&lines, Some(1));
        assert_eq!(shown.iter().map(|l| l.1).collect::<Vec<_>>(), [false, true, false]);
        for (encoding, bom) in [(GB18030, &b""[..]), (UTF_8, b"\xef\xbb\xbf")] {
            let (raw, ..) = encoding.encode("[00:01]中文");
            assert_eq!(parse_lyrics(&decode(&[bom, &raw].concat()).unwrap()), vec![(1.0, "中文".into())]);
        }
        let utf16: Vec<u8> = "\u{feff}[00:01]中".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(parse_lyrics(&decode(&utf16).unwrap())[0].1, "中");
    }
}
