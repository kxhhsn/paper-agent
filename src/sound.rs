//! How Chinese words sound. Speech recognition writes 新化 for 兴化 and 杰轮
//! for 杰伦, so names are also compared by their pronunciation.

use pinyin::ToPinyin;

/// Latin spelling without tones or spaces, for example `kunshan`. Letters and
/// digits stay, everything else is left out.
pub fn latin(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for (c, spelled) in text.chars().zip(text.to_pinyin()) {
        match spelled {
            Some(sound) => out.push_str(&sound.plain().replace('ü', "u")),
            None => {
                let plain = c.to_lowercase().map(|c| if c == 'ü' { 'u' } else { c });
                out.extend(plain.filter(char::is_ascii_alphanumeric));
            }
        }
    }
    out
}

/// The first letter of every syllable, for example `ks`.
pub fn initials(text: &str) -> String {
    text.to_pinyin().flatten().filter_map(|sound| sound.plain().chars().next()).collect()
}

/// Syllables, with sounds merged that recognisers and dialects confuse:
/// in/ing, en/eng, an/ang, z/zh, c/ch, s/sh, n/l, f/h.
pub fn syllables(text: &str) -> Vec<String> {
    let one = |c: char, spelled: Option<pinyin::Pinyin>| {
        let Some(sound) = spelled.map(|s| s.plain().to_string()) else {
            return c.to_lowercase().find(|c| c.is_alphanumeric()).map(String::from);
        };
        let sound = match sound.strip_suffix('g') {
            Some(short) if short.ends_with('n') && !short.ends_with("on") => short.to_string(),
            _ => sound,
        };
        let sound = match sound.split_at_checked(2) {
            Some((first @ ("zh" | "ch" | "sh"), rest)) => format!("{}{rest}", &first[..1]),
            _ => sound,
        };
        Some(match sound.as_bytes().first() {
            Some(b'n') => format!("l{}", &sound[1..]),
            Some(b'h') if sound.starts_with("hu") && sound != "hu" => format!("f{}", &sound[2..]),
            _ => sound,
        })
    };
    text.chars().zip(text.to_pinyin()).filter_map(|(c, s)| one(c, s)).collect()
}

/// Whether two names could be the same word for a listener.
pub fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (syllables(a), syllables(b));
    a.len() >= 2 && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spelling() {
        assert_eq!((latin("昆山"), initials("昆山")), ("kunshan".into(), "ks".into()));
        assert_eq!(latin("New York"), "newyork");
        assert_eq!((latin("吕梁"), latin("Lüliang")), ("luliang".into(), "luliang".into()));
        assert_eq!(latin("，。"), "");
    }

    #[test]
    fn similar_words() {
        for (a, b) in [
            ("兴化", "新化"),
            ("周杰伦", "周杰轮"),
            ("晴天", "秦天"),
            ("上海", "桑海"),
            ("南京", "兰京"),
            ("ABC", "abc"),
        ] {
            assert!(alike(a, b), "{a} {b}");
        }
        for (a, b) in [("上海", "北京"), ("晴天", "晴天娃娃"), ("山", "三"), ("东方", "当方"), ("", "")]
        {
            assert!(!alike(a, b), "{a} {b}");
        }
    }
}
