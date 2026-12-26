//! Wishes for music that name no song, in any order of words: “从本地随便放
//! 一首中文歌”. And short words that only mean a song while one plays.

use std::sync::LazyLock;

use regex::Regex;

use super::music::{AFTER, BEFORE, KINDS, MOODS, source_named};
use super::{EDGE, MusicAction, NOISE, contains_any};
use crate::sound;

/// Some music without a name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    /// Where from, or empty.
    pub source: &'static str,
    /// What kind, in the words of the user, or empty.
    pub kind: String,
    /// Not the present song again.
    pub another: bool,
}

// The words of such a wish. Longer ones stand before their beginnings.
pattern!(
    WORD,
    &format!(
        r"(?ix)^(?:
          (?P<source>网易云音乐|网易云|QQ音乐|QQ|酷狗音乐|酷狗|NAS音乐服务器|音乐服务器|NAS|网络电台|电台|广播|本地音乐|本地歌曲|本地)
        | (?P<kind>儿歌|情歌|老歌|新歌|热歌|金曲|{MOODS}|{KINDS})
        | (?P<song>歌曲|歌儿|歌|音乐|乐曲|曲子)
        | (?P<another>换成|换个|换|切换|切|别的|其他的?|其它的?|另外的?|另|随便|随机|任意|任何|一首|两首|几首|首|一段|一支)
        | (?P<verb>播放|拨放|播|放|来|听|点|整|搞|弄|选|挑|找|唱)
        | (?P<other>那么|那|么|就|你|您|请|麻烦|帮忙|帮我|帮|给我|给|我|想要|想|要|能不能|可不可以|可以|能|直接|快点|快|好的|好吗|好不好|好|行吗
            |行不行|行|吗|嗯|呃|啊|哦|吧|呀|呢|嘛|了|的|不是|不对|说|是|意思|现在|先|从|在|用|到|里面|里边|里|上面|上|当中|中|一下|让|都行|都可以
            |什么都|谢谢|喂|哎|诶|小爱同学|小爱|比较|稍微|更|有点|又|和|而且|再|一些|一点|一个|一|些|个|段|支|点儿)
        )"
    )
);
// Only somebody who knows the conversation can tell which song this is.
pattern!(REFERS, r"你(?:之前|刚才|刚刚|上次)?说|那(?:个|几?首|些)|第[一二三四五六七八九十\d]");
// 《安静》 and 《温柔》 are songs.
pattern!(MOOD_ONLY, &format!("^(?:播放|拨放|播|放|听)?(?:{MOODS})$"));

/// A wish for some music, if the sentence says nothing else.
pub fn open_wish(text: &str) -> Option<Wish> {
    let text = NOISE.replace_all(text, "");
    let asks = text.contains('吗') && !contains_any(&text, &["能", "可以", "好吗", "行吗"]);
    if asks || text.chars().count() > 40 || MOOD_ONLY.is_match(&text) || REFERS.is_match(&text) {
        return None;
    }
    let (mut wish, mut rest) = (Wish::default(), &*text);
    let (mut wants, mut song) = (false, contains_any(&text, &["首", "曲"]));
    while !rest.is_empty() {
        let found = WORD.captures(rest)?;
        if let Some(source) = found.name("source") {
            wish.source = source_named(source.as_str());
        } else if let Some(kind) = found.name("kind") {
            wish.kind.push_str(kind.as_str());
        }
        wants |= found.name("verb").is_some() || found.name("another").is_some();
        song |= found.name("song").is_some();
        wish.another |= found.name("another").is_some();
        rest = &rest[found[0].len()..];
    }
    // Everybody wants good music.
    let kind = wish.kind.replace("好听", "");
    if !song && kind == "新" {
        (wish.another, wish.kind) = (true, String::new());
    } else {
        wish.kind = kind;
    }
    let some = song || !wish.kind.is_empty() || !wish.source.is_empty();
    (wants && some).then_some(wish)
}

// ---------------------------------------------------------- short commands

pattern!(
    CHANGE_ONLY,
    &format!(
        r"(?x){BEFORE}(?:(?:换|切)(?:掉|了|一换|一下|一个|个|换)?|跳过|过|下一个|来[个点]别的|不要这一?[个首]|不是这一?[个首]){AFTER}"
    )
);
pattern!(
    DISLIKED,
    r"^(?:这一?首|这个|这)?(?:歌|曲子|音乐)?(?:真的?|也|实在)?(?:太|好|很)?(?:难听|不好听|没意思|无聊|听腻|听烦|不喜欢)(?:这一?首|这个)?(?:歌)?(?:了|啊|呀|吧|死了)*$"
);
/// What recognisers write with other characters of the same sound.
const COMMANDS: [(&str, MusicAction); 22] = [
    ("下一首", MusicAction::Next),
    ("下一首歌", MusicAction::Next),
    ("下首歌", MusicAction::Next),
    ("下一曲", MusicAction::Next),
    ("换一首", MusicAction::Next),
    ("换一首歌", MusicAction::Next),
    ("再换一首", MusicAction::Next),
    ("换首歌", MusicAction::Next),
    ("换个歌", MusicAction::Next),
    ("换歌", MusicAction::Next),
    ("切歌", MusicAction::Next),
    ("切换歌曲", MusicAction::Next),
    ("下一个", MusicAction::Next),
    ("上一首", MusicAction::Previous),
    ("上一首歌", MusicAction::Previous),
    ("暂停", MusicAction::Pause),
    ("暂停播放", MusicAction::Pause),
    ("暂停音乐", MusicAction::Pause),
    ("停止播放", MusicAction::Stop),
    ("关闭音乐", MusicAction::Stop),
    ("继续播放", MusicAction::Resume),
    ("继续", MusicAction::Resume),
];

/// Short words that are only clear while music plays: “换一个”, “太难听了”, and
/// “下一手” for 下一首.
pub fn short_command(text: &str) -> Option<MusicAction> {
    let text = text.trim().trim_matches(EDGE);
    if CHANGE_ONLY.is_match(text) || DISLIKED.is_match(text) {
        return Some(MusicAction::Next);
    }
    let text = NOISE.replace_all(text, "");
    if text.chars().count() > 5 {
        return None;
    }
    COMMANDS.into_iter().find(|(command, _)| sound::alike(&text, command)).map(|(_, action)| action)
}

// --------------------------------------------------------------- languages

/// Languages that can be told by the letters of a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tongue {
    Chinese,
    English,
    Japanese,
    Korean,
    Foreign,
}

const TONGUES: [(Tongue, &[&str]); 5] = [
    (Tongue::Chinese, &["中文", "国语", "华语", "普通话"]),
    (Tongue::English, &["英文", "英语"]),
    (Tongue::Japanese, &["日文", "日语"]),
    (Tongue::Korean, &["韩文", "韩语"]),
    (Tongue::Foreign, &["外语", "外国", "外文", "欧美"]),
];

impl Tongue {
    /// Whether a song has a name in this language.
    pub fn fits(self, title: &str, artist: &str) -> bool {
        let any = |text: &str, range: fn(char) -> bool| text.chars().any(range);
        let han = |c: char| ('\u{3400}'..='\u{9fff}').contains(&c);
        let kana = |c: char| ('\u{3040}'..='\u{30ff}').contains(&c);
        let hangul = |c: char| ('\u{ac00}'..='\u{d7af}').contains(&c);
        let other = any(title, kana) || any(title, hangul) || any(artist, kana) || any(artist, hangul);
        match self {
            Self::Chinese => any(title, han) && !other,
            Self::English => {
                title.contains(|c: char| c.is_ascii_alphabetic()) && !any(title, han) && !any(artist, han) && !other
            }
            Self::Japanese => any(title, kana) || any(artist, kana),
            Self::Korean => any(title, hangul) || any(artist, hangul),
            Self::Foreign => !any(title, han) && !any(artist, han),
        }
    }
}

/// The language in a kind of music, and what else it says.
pub fn tongue(kind: &str) -> (Option<Tongue>, String) {
    if contains_any(kind, &["非", "不", "除"]) {
        let foreign = contains_any(kind, &["中文", "国语", "华语"]);
        return match contains_any(kind, &["英文", "英语", "外语", "外国"]) {
            _ if foreign => (Some(Tongue::Foreign), String::new()),
            true => (Some(Tongue::Chinese), String::new()),
            // Anything else is for somebody who understands it.
            false => (None, kind.to_string()),
        };
    }
    let named = |(tongue, names): &(Tongue, &[&str])| names.iter().any(|name| kind.contains(name)).then_some(*tongue);
    let found = TONGUES.iter().find_map(named);
    let mut rest = kind.to_string();
    for name in TONGUES.iter().flat_map(|(_, names)| *names) {
        rest = rest.replace(name, "");
    }
    for word in ["歌曲", "音乐", "的歌"] {
        rest = rest.replace(word, "");
    }
    let rest = rest.trim_matches(['的', '歌', ' ', '、']).to_string();
    (found, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wishes_are_understood_in_any_order() {
        let wish = |source, kind: &str, another| Some(Wish { source, kind: kind.into(), another });
        for (text, expected) in [
            ("换一首中文歌。", wish("", "中文", true)),
            ("从本地音乐里面随便播放一首中文歌", wish("local", "中文", true)),
            ("那你就从本地随便给我放一首歌吧", wish("local", "", true)),
            ("不是，我说的随便一首歌。", wish("", "", true)),
            ("不是我说的随便一首歌", wish("", "", true)),
            ("放一首音乐。", wish("", "", true)),
            ("播放音乐", wish("", "", false)),
            ("我想听歌", wish("", "", false)),
            ("来点轻松的", wish("", "轻松", false)),
            ("放点欢快一点的英文歌", wish("", "欢快英文", false)),
            ("用QQ音乐随便放一首", wish("qq", "", true)),
            ("放一首老歌", wish("", "老歌", true)),
            ("来点新的音乐", wish("", "新", false)),
            ("能不能放点好听的歌", wish("", "", false)),
            ("播放电台", wish("radio", "", false)),
            ("换一首本地音乐。", wish("local", "", true)),
            ("换本地的歌", wish("local", "", true)),
            ("播放本地音乐。", wish("local", "", false)),
        ] {
            assert_eq!(open_wish(text), expected, "{text}");
        }
        for text in "播放晴天 你听歌吗 放心 播放安静 安静 老是这几首 播放老男孩 放首中国人 今天天气怎么样 换个城市 我想听故事 随便 \
            你想要什么 不要放歌 播放新闻 放松一下 这首歌叫什么 能帮我个忙吗 换一个 放学了 我要听你说 就放你说的那几首里面的 放第二首歌"
            .split_whitespace()
        {
            assert_eq!(open_wish(text), None, "{text}");
        }
    }

    #[test]
    fn short_words_change_the_song() {
        for text in "换一个 下一个 换掉 换 切 跳过 再换一个 不要这个 太难听了 不好听 这首不好听 难听死了 欢歌 切割 换个 下一手 换一手 夏一首 不喜欢这首"
            .split_whitespace()
        {
            assert_eq!(short_command(text), Some(MusicAction::Next), "{text}");
        }
        for (text, action) in
            [("赞停", MusicAction::Pause), ("尚一首", MusicAction::Previous), ("寄续", MusicAction::Resume)]
        {
            assert_eq!(short_command(text), Some(action), "{text}");
        }
        for text in "你好 谢谢 好听 我喜欢这首 上海 今天 换个城市 过来 一个 天气".split_whitespace()
        {
            assert_eq!(short_command(text), None, "{text}");
        }
    }

    #[test]
    fn languages_show_in_the_names() {
        assert_eq!(tongue("欢快英文"), (Some(Tongue::English), "欢快".into()));
        assert_eq!(tongue("中文歌"), (Some(Tongue::Chinese), String::new()));
        assert_eq!(tongue("适合开车的歌"), (None, "适合开车".into()));
        assert_eq!(tongue("非英文"), (Some(Tongue::Chinese), String::new()));
        assert_eq!(tongue("不要中文的"), (Some(Tongue::Foreign), String::new()));
        assert_eq!(tongue("不吵的"), (None, "不吵的".into()));
        for (title, artist, fits) in [
            ("晴天", "周杰伦", [true, false, false, false, false]),
            ("Dream It Possible", "Delacey", [false, true, false, false, true]),
            ("Always Online", "林俊杰", [false, false, false, false, false]),
            ("さくら", "森山直太朗", [false, false, true, false, false]),
            ("연애의 조건", "BESTie", [false, false, false, true, true]),
        ] {
            let all = [Tongue::Chinese, Tongue::English, Tongue::Japanese, Tongue::Korean, Tongue::Foreign];
            assert_eq!(all.map(|tongue| tongue.fits(title, artist)), fits, "{title}");
        }
    }
}
