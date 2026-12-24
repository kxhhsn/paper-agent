//! What a spoken sentence asks for, decided without a model.
//!
//! Only short, explicit commands are recognised. Questions, negations and
//! explanations always continue as normal conversation.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).expect("valid pattern"));
    };
}

/// Characters stripped around a command.
const EDGE: &[char] = &['，', '。', '！', '？', '!', '?', ' '];

fn contains_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

// ---------------------------------------------------------------- screen

pattern!(SPACES, r"\s+");
pattern!(SCREEN_LEAD, r"^(?:(?:请你|你帮我|你给我|请|麻烦|帮我|给我|能不能帮我|可以帮我|能否帮我))+,?");
pattern!(SCREEN_TAIL, r"(?:一下)?(?:吧|好吗|好不好|可以吗)?$");
pattern!(SCREEN_OPEN, r"^(?:打开|进入|切换到|切到|显示|回到|返回)(.+)$");
pattern!(SCREEN_SHOW, r"^把(.+?)(?:打开|显示出来|切出来)$");

/// Dashboard actions with the sentence that confirms them.
pub fn screen_command(text: &str) -> Option<(&'static [&'static str], String)> {
    let text = SPACES.replace_all(text, "");
    let text = text.trim_matches(['，', '。', '！', '？', '、', ',', '.', '!', '?', '；', ';', '：', ':', ' ']);
    let text = SCREEN_LEAD.replace(text, "");
    let text = SCREEN_TAIL.replace_all(&text, "");
    let single: Option<(&'static [&'static str], &str)> = match &*text {
        "返回" | "返回上一页" | "回到上一页" | "上一页" => Some((&["back"], "好的，返回上一页。")),
        "向左" | "往左" | "向左切换" | "往左切换" => Some((&["left"], "好的。")),
        "向右" | "往右" | "向右切换" | "往右切换" => Some((&["right"], "好的。")),
        "向上" | "往上" | "向上选择" | "往上选择" => Some((&["up"], "好的。")),
        "向下" | "往下" | "向下选择" | "往下选择" => Some((&["down"], "好的。")),
        "确认" | "确定" | "按确认" | "按确定" | "按确认键" | "按确定键" => {
            Some((&["confirm"], "好的。"))
        }
        _ => None,
    };
    if let Some((actions, reply)) = single {
        return Some((actions, reply.to_string()));
    }
    let found = SCREEN_OPEN.captures(&text).or_else(|| SCREEN_SHOW.captures(&text))?;
    let (actions, name): (&'static [&'static str], &str) = match &found[1] {
        "资产" | "资产页面" | "资产界面" | "资产看板" | "行情" | "行情页面" | "股票" | "股票页面" => {
            (&["open_assets"], "行情页面")
        }
        "天气" | "天气页面" | "天气界面" | "天气页" | "天气看板" => (&["open_weather"], "天气页面"),
        "时钟" | "时钟页面" | "时间" | "时间页" | "时间页面" | "时间界面" => {
            (&["open_clock"], "时钟")
        }
        "音乐" | "音乐页面" | "音乐界面" | "音乐页" | "音乐播放器" | "播放页面" => {
            (&["open_music"], "音乐页面")
        }
        "选歌" | "选歌页面" | "选歌界面" | "歌曲列表" | "音乐列表" | "歌单" => {
            (&["open_music", "music_list"], "选歌页面")
        }
        "首页" | "主页面" | "主页" | "看板首页" => (&["home"], "首页"),
        _ => return None,
    };
    Some((actions, format!("好的，已打开{name}。")))
}

// ----------------------------------------------------------------- music

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUp {
    /// The user says the login is done.
    Ready,
    Cancel,
    /// Which song was it?
    Recall,
    Retry,
}

impl FollowUp {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Cancel => "cancel",
            Self::Recall => "recall",
            Self::Retry => "retry",
        }
    }
}

pattern!(FOLLOW_NOISE, r"[\s，。！？、,.!?；;：:]");
pattern!(
    FOLLOW_READY,
    r"^(?:请|你|帮我|我|已经|已|这边|现在|都|刚才|qq音乐|qq)*(?:登录|登上|登好|扫码|扫完)(?:成功|好了|好|过|完|了|啦|的|啊)*$"
);
pattern!(FOLLOW_CANCEL, r"^(?:取消|算了|不放了|不要(?:再)?试了|不用(?:再)?试了|别放了|别再试了|取消播放|取消点歌)$");
pattern!(
    FOLLOW_RECALL,
    r"^(?:请问|你|那|我|刚才|刚刚|前面|之前|刚|要|想|让你|说|播放|点|放|听|的)*(?:什么歌|哪首歌|哪一首|歌名是什么)(?:啊|呀|呢|了)*$"
);
pattern!(
    FOLLOW_RETRY,
    r"^(?:呃|嗯|那|好|了|现在|我|都|刚刚|刚才|这边|已经|已|qq音乐|qq|登录|登上|登好|扫码|成功|过|完成|完|啦|啊|请|你|让他|让它|帮我|给我|麻烦|可以|就|能不能)*(?:重试|重新试|再试|再尝试|重新播放|再播放|再放|继续播放刚才|播放刚才|再搜|重新搜|试试)(?:试|着|搜|播放|一下|下|一遍|一次|一首|刚才|之前|的|那首|这首|歌|音乐|吧|呢|看看|好吗|可以吗)*$"
);

/// A remark about a song request that is still waiting. Never inferred from a
/// negation, from the assistant's own words or from a login alone.
pub fn follow_up(text: &str) -> Option<FollowUp> {
    let value = FOLLOW_NOISE.replace_all(text, "").to_lowercase().replace("登陆", "登录");
    if value.chars().count() > 80 {
        return None;
    }
    [
        (&*FOLLOW_READY, FollowUp::Ready),
        (&*FOLLOW_CANCEL, FollowUp::Cancel),
        (&*FOLLOW_RECALL, FollowUp::Recall),
        (&*FOLLOW_RETRY, FollowUp::Retry),
    ]
    .into_iter()
    .find(|(pattern, _)| pattern.is_match(&value))
    .map(|(_, kind)| kind)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicAction {
    Play,
    Pause,
    Resume,
    Stop,
    Next,
    Previous,
    /// Some seconds on in the song; the query tells how many.
    Forward,
    Rewind,
    /// The same song from its beginning.
    Restart,
    /// Another source; the query is its name, or empty for the next one.
    Switch,
}

impl MusicAction {
    pub const ALL: [Self; 10] = [
        Self::Play,
        Self::Pause,
        Self::Resume,
        Self::Stop,
        Self::Next,
        Self::Previous,
        Self::Forward,
        Self::Rewind,
        Self::Restart,
        Self::Switch,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Stop => "stop",
            Self::Next => "next",
            Self::Previous => "previous",
            Self::Forward => "forward",
            Self::Rewind => "rewind",
            Self::Restart => "restart",
            Self::Switch => "switch",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == text)
    }
}

pattern!(MUSIC_LEAD, r"^(?:请帮我|请给我|请|麻烦|帮我|给我|能不能帮我|我要|我想)");
pattern!(MUSIC_PLAY, r"^(?:播放|拨放|放一首|放首|放点|放一下|放|来一首|来首)(.*)$");
pattern!(MUSIC_FILLER, r"^(?:一首|首|一下|点)");
// “音乐之声” is the name of a station.
pattern!(MUSIC_KIND, r"^(?:音乐|歌曲)([^之])");
pattern!(MUSIC_TAIL, r"(?:这首歌|这首歌曲|这首音乐|这首|的歌曲|的歌|歌曲|音乐|歌)$");

pub fn music_command(text: &str) -> Option<(MusicAction, String)> {
    use MusicAction::*;
    let text = text.trim().trim_matches(EDGE);
    let text = MUSIC_LEAD.replace(text, "");
    let text = text.trim();
    let control = match text {
        "暂停" | "暂停播放" | "暂停音乐" | "音乐暂停" | "先暂停" | "先暂停一下" | "暂停一下" => {
            Some(Pause)
        }
        "继续" | "继续播放" | "继续播放音乐" | "继续音乐" | "恢复播放" | "恢复音乐" => {
            Some(Resume)
        }
        "停止" | "停止播放" | "停止音乐" | "关闭音乐" | "音乐关掉" | "关掉音乐" | "别放了" => {
            Some(Stop)
        }
        "下一首" | "下首" | "换一首" | "换首歌" | "播放下一首" | "切歌" => Some(Next),
        "上一首" | "上首" | "播放上一首" => Some(Previous),
        _ => None,
    };
    if let Some(action) = control {
        return Some((action, String::new()));
    }
    if let Some(found) = steering(text) {
        return Some(found);
    }
    if contains_any(text, &["能不能播放", "可以播放吗", "会播放吗", "为什么", "怎么播放"]) {
        return None;
    }
    let found = MUSIC_PLAY.captures(text)?;
    let query = found[1].trim().trim_matches(['《', '》', '"', '\'', ' ']);
    let query = MUSIC_FILLER.replace(query, "");
    let query = MUSIC_KIND.replace(query.trim(), "$1");
    let query = MUSIC_TAIL.replace(query.trim(), "");
    Some((Play, query.trim().to_string()))
}

const NUMBER: &str = r"\d{1,3}|[一二两三四五六七八九十半]{1,3}";
pattern!(
    JUMP,
    &format!(
        r"^(?:(?P<on>往前快进|向前快进|快进)|(?P<back>往后退|往回倒|往回退|倒回去|后退|快退|倒退|倒回))(?:到)?(?:(?P<count>{NUMBER})(?:个)?(?P<unit>秒钟|秒|分钟|分))?(?:一下|一点|一些|点)?$"
    )
);
pattern!(
    RESTART,
    r"^(?:从头开始|从头|重头)(?:再)?(?:播放|放|播|听|来)(?:一遍|一次)?(?:这首歌?|这一首)?$|^(?:重新播放|重新放|再放一遍|再播一遍|再听一遍)(?:这首歌?|这一首)?$"
);
pattern!(SOURCE_NEXT, r"^(?:切换|更换|换|切)(?:一下|一个|个|下一个)?(?:音源|音乐源|音乐来源)$|^下一个音源$");
pattern!(
    SOURCE_TO,
    r"(?i)^(?:把?(?:音源|音乐源|音乐来源|音乐))?(?:切换到|切换成|切换为|切到|切成|换到|换成|换为|改成|改用|改为|转到)(网易云音乐|网易云|QQ音乐|QQ|酷狗音乐|酷狗|NAS音乐服务器|NAS|音乐服务器|服务器|网络电台|网络音乐|电台|广播|本地音乐|本地歌曲|本地)$"
);
// Other things can be opened too, so here the name has to be clear. A
// station that is “opened” plays at once.
pattern!(SOURCE_OPEN, r"(?i)^(?:打开|进入)(网易云音乐|网易云|QQ音乐|酷狗音乐|酷狗|音乐服务器|本地音乐)$");

/// Going forward or back in a song, and changing the source.
fn steering(text: &str) -> Option<(MusicAction, String)> {
    let text = SPACES.replace_all(text, "");
    let text = SCREEN_TAIL.replace_all(text.trim_matches(EDGE), "");
    if let Some(found) = JUMP.captures(&text) {
        let count = found.name("count").map_or(Some(10.0), |count| spoken_number(count.as_str()))?;
        let minutes = found.name("unit").is_some_and(|unit| unit.as_str().starts_with('分'));
        let seconds = if minutes { count * 60.0 } else { count };
        let action = if found.name("on").is_some() { MusicAction::Forward } else { MusicAction::Rewind };
        return Some((action, format!("{seconds:.0}")));
    }
    if RESTART.is_match(&text) {
        return Some((MusicAction::Restart, String::new()));
    }
    if SOURCE_NEXT.is_match(&text) {
        return Some((MusicAction::Switch, String::new()));
    }
    let found = SOURCE_TO.captures(&text).or_else(|| SOURCE_OPEN.captures(&text))?;
    Some((MusicAction::Switch, source_named(&found[1]).to_string()))
}

/// A number below a hundred, in digits or as it is spoken.
fn spoken_number(text: &str) -> Option<f64> {
    if text == "半" {
        return Some(0.5);
    }
    if let Ok(number) = text.parse() {
        return Some(number);
    }
    let digit = |c: char| match c {
        '两' => Some(2),
        _ => "一二三四五六七八九".chars().position(|d| d == c).map(|i| i + 1),
    };
    let (tens, ones) = match text.split_once('十') {
        Some((tens, ones)) => (if tens.is_empty() { 1 } else { digit(tens.chars().next()?)? }, ones),
        None => (0, text),
    };
    let ones = match ones.chars().count() {
        0 => 0,
        1 => digit(ones.chars().next()?)?,
        _ => return None,
    };
    Some((tens * 10 + ones) as f64)
}

/// The source people mean by a name.
fn source_named(name: &str) -> &'static str {
    match SPACES.replace_all(name, "").to_lowercase().as_str() {
        "网易云音乐" | "网易云" => "netease",
        "qq音乐" | "qq" => "qq",
        "酷狗音乐" | "酷狗" => "kugou",
        "本地" | "本地音乐" | "本地歌曲" => "local",
        "在线" => "online",
        "音乐服务器" | "服务器" | "nas" | "nas音乐服务器" => "server",
        _ => "radio",
    }
}

const SOURCES: &str = "网易云音乐|网易云|QQ\\s*音乐|酷狗音乐|酷狗|音乐服务器|服务器|NAS|网络电台|电台|广播|本地|在线";
const PLAY: &str = "播放|拨放|放一首|放首|放|来一首";
pattern!(SOURCED_LEAD, r"^(?:(?:请你|请|麻烦你|麻烦|帮我|给我|我要|我想)\s*)+");
pattern!(SOURCED_RADIO, r"^(?:打开|收听|听一下|听|我想听|我要听)(?:网络)?(?:电台|广播)(?:吧|好吗|可以吗)?$");
pattern!(SOURCED_BEFORE, &format!(r"(?i)^(?:用|在|从)?\s*({SOURCES})(?:上|里)?\s*({PLAY})(.*)$"));
pattern!(SOURCED_AFTER, &format!(r"(?i)^({PLAY})\s*({SOURCES})(?:上的?|里的?|的)?(.*)$"));

/// Source and query when the user names a music service.
pub fn sourced_music_command(text: &str) -> Option<(&'static str, String)> {
    let words = text.trim().trim_matches(EDGE);
    let words = SOURCED_LEAD.replace(words, "");
    if SOURCED_RADIO.is_match(&words) {
        return Some(("radio", String::new()));
    }
    let (source, verb, tail) = if let Some(c) = SOURCED_BEFORE.captures(&words) {
        (c[1].to_string(), c[2].to_string(), c[3].to_string())
    } else {
        let c = SOURCED_AFTER.captures(&words)?;
        (c[2].to_string(), c[1].to_string(), c[3].to_string())
    };
    let (MusicAction::Play, query) = music_command(&format!("{verb}{tail}"))? else { return None };
    Some((source_named(&source), query))
}

pattern!(REFUSAL, r"不要|不用|别再|不想|不许|取消|为什么|怎么");

/// Whether the user's own words support a playback action chosen by a model.
pub fn music_action_supported(action: MusicAction, text: &str) -> bool {
    let words: &[&str] = match action {
        MusicAction::Play => &["播", "放", "听", "歌", "音乐", "曲", "电台", "广播", "来一首", "来点", "来首"],
        MusicAction::Pause => &["暂停", "停一下", "先停"],
        MusicAction::Stop => &["停止", "关闭音乐", "关掉", "别放了", "停了"],
        MusicAction::Resume => &["继续", "恢复播放", "接着"],
        MusicAction::Next => &["下一首", "下首", "切歌", "换首", "换歌", "换一"],
        MusicAction::Previous => &["上一首", "上首", "前一首"],
        MusicAction::Forward => &["快进", "往前", "跳过", "前进"],
        MusicAction::Rewind => &["后退", "快退", "倒", "退回"],
        MusicAction::Restart => &["从头", "重头", "重新", "再放", "再听"],
        MusicAction::Switch => &["音源", "切", "换", "改用", "改成", "打开"],
    };
    contains_any(text, words)
}

pub fn refuses(text: &str) -> bool {
    REFUSAL.is_match(text)
}

// --------------------------------------------------------------- weather

const WEATHER_WORDS: [&str; 12] = [
    "天气",
    "气温",
    "室外温度",
    "户外温度",
    "下不下雨",
    "下雨",
    "降雨",
    "下雪",
    "刮风",
    "天气预报",
    "冷不冷",
    "热不热",
];
const QUESTION_CUES: [&str; 20] = [
    "?",
    "？",
    "吗",
    "么",
    "怎么样",
    "如何",
    "多少",
    "几度",
    "几级",
    "咋样",
    "是否",
    "会不会",
    "查",
    "播报",
    "请问",
    "冷不冷",
    "热不热",
    "下不下雨",
    "情况",
    "？",
];
// A plain “温度” may belong to electronics, food or the body.
pattern!(
    OTHER_TEMPERATURE,
    r"(?i)电脑|计算机|笔记本|手机|平板|显卡|处理器|CPU|GPU|主板|硬盘|服务器|水温|水的温度|体温|身体|发烧|宝宝|孩子|室内|屋里|房间|冰箱|烤箱|食物|开水|沸水|油温|电池|机器|设备"
);
pattern!(
    WEATHER_NEGATION,
    r"(?:不要|不用|不必|不需要|别|别再).{0,12}(?:查|问|说|提|播报|听).{0,12}(?:天气|气温|温度|下雨|下雪|冷不冷|热不热|多少度|几度)|(?:天气|气温|温度).{0,10}(?:已经知道|不需要|不用|别再|不要)|(?:不需要|不用|不要).{0,5}(?:天气|气温|温度)"
);
pattern!(
    TEMPERATURE_HERE,
    r"(?:今天|明天|后天|现在|当前|目前|当地|本地|这里).*(?:温度|多少度|几度)|(?:温度|多少度|几度).*(?:今天|明天|后天|现在|当前|目前|当地|本地|这里)"
);

pub fn weather_negated(text: &str) -> bool {
    WEATHER_NEGATION.is_match(text)
}

pub fn is_weather_request(text: &str) -> bool {
    if weather_negated(text) {
        return false;
    }
    let other = OTHER_TEMPERATURE.is_match(text);
    if other && !contains_any(text, &["天气", "室外温度", "户外温度", "下雨", "降雨", "下雪"]) {
        return false;
    }
    let question = contains_any(text, &QUESTION_CUES);
    if !contains_any(text, &WEATHER_WORDS) && (other || !question || !TEMPERATURE_HERE.is_match(text)) {
        return false;
    }
    if contains_any(text, &["为什么", "怎么形成", "如何形成", "什么是", "形成原理"]) {
        return false;
    }
    if question {
        return true;
    }
    // Short standalone requests such as “上海天气”.
    let compact = text.trim_matches([' ', '\t', '\r', '\n', '，', '。', '！', '!']);
    compact.chars().count() <= 8
        && (compact.ends_with("天气") || compact.ends_with("气温"))
        && !compact.starts_with(['我', '你', '他', '她', '它'])
}

pattern!(
    CITY_MARKER,
    r"天气预报|室外温度|户外温度|天气|气温|下不下雨|下雨|降雨|下雪|刮风|冷不冷|热不热|温度|多少度|几度"
);
pattern!(
    CITY_ASK,
    r"^(?:(?:播报一下|播报|报一下|说一下|说说|你好|请问|请你|麻烦你|麻烦|你帮我|你给我|你|帮我|给我|我想知道|我想问|我想看|查询一下|查一下|查询|查查|告诉我|看看|看一下|请)[，,\s]*)+"
);
pattern!(
    CITY_LEAD,
    r"^(?:(?:现在|当前|目前|此刻|实时|(?:我们|咱们|我|咱)?(?:当地|本地|这里|这边|这儿)|的|和|跟|与|到)[，,\s]*)+"
);
pattern!(
    CITY_TRAIL,
    r"(?:(?:现在|当前|目前|此刻|实时|(?:我们|咱们|我|咱)?(?:当地|本地|这里|这边|这儿)|的|和|跟|与|到|会不会|是否|有没有|会|要不要)[，,\s]*)+$"
);
pattern!(
    CITY_AFTER,
    r"^(?:(?:情况|怎么样|如何|咋样|是多少度|是多少|多少度|多少|是几度|几度|几级|吗|呢|呀|啊|请问|查询|(?:我们|咱们|我|咱)?(?:当地|本地|这里|这边|这儿))[，,。？?！!\s]*)+"
);
pattern!(CITY_LINK, r"^(?:是|在|城市是)[，,\s]*");
pattern!(CITY_END, r"(?:的|呢|吗|呀|啊)$");
pattern!(CITY_NAME, r"^[\u4e00-\u9fffA-Za-z· .-]+$");

/// The city around a weather question: `Some("")` when none was named, `None`
/// when the sentence is unclear. Words are only dropped at the edges, because
/// a place name may contain any of them (“会” in 会泽).
pub fn weather_city(text: &str) -> Option<String> {
    let marker = CITY_MARKER.find(text)?;
    let edge = ['，', ',', '。', '？', '?', '！', '!', ' ', '\t', '\r', '\n'];
    let before = CITY_ASK.replace(&text[..marker.start()], "");
    let before = CITY_LEAD.replace(&before, "");
    let before = CITY_TRAIL.replace(&before, "");
    let before = before.trim_matches(edge);
    let after = CITY_AFTER.replace(&text[marker.end()..], "");
    let after = CITY_LINK.replace(&after, "");
    let after = CITY_END.replace(after.trim_matches(edge), "");
    let after = after.trim();
    if !before.is_empty() && !after.is_empty() {
        return None;
    }
    let city = if before.is_empty() { after } else { before };
    if city.chars().count() > 20 || (!city.is_empty() && !CITY_NAME.is_match(city)) {
        return None;
    }
    Some(city.to_string())
}

/// How an explicit weather question can be handled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeatherAsk {
    /// The city was not understood.
    Unclear,
    /// Look up this city, where empty means the default one: now, or on these
    /// days counted from today.
    City(String, Option<Range<usize>>),
}

pattern!(
    WHEN,
    r"(?x)
    (?P<after3>大后天) | (?P<after2>后天) | (?P<after1>明天|明日|明早|明晚) | (?P<today>今天|今日|今晚|今早|今夜)
    | (?P<weekend>(?:(?P<nextend>下(?:个)?)|这(?:个)?|本)?周末)
    | (?P<week>(?P<next>下下?(?:个)?)|这(?:个)?|本)?(?:周|星期|礼拜)(?P<day>[一二三四五六日天])
    | (?P<whole>(?P<wholenext>下(?:个)?)|这(?:个)?|本)(?:周|星期|礼拜)
    | (?:未来|接下来|今后|往后)(?:的)?(?P<count>[一二两三四五六七八九十]|\d{1,2})(?:天|日)
    | (?P<few>(?:未来|接下来|今后|这|最近|近)(?:的)?(?:几|些)天|未来)
    | (?P<report>☀?预报)"
);

/// The days a question is about, counted from today, and the question without
/// them. `today` is the day of the week, where 0 is Monday.
fn weather_days(text: &str, today: usize) -> (Option<Range<usize>>, String) {
    const DAYS: &str = "一二三四五六日";
    // The 天 in 下周天气 is no Sunday, and 今天气温 has no 天气 in it.
    let text = &*text.replace("气温", "♨").replace("天气", "☀");
    let mut days: Option<Range<usize>> = None;
    let mut report = false;
    for found in WHEN.captures_iter(text) {
        let has = |name: &str| found.name(name).is_some();
        let range = if has("after3") {
            3..4
        } else if has("after2") {
            2..3
        } else if has("after1") {
            1..2
        } else if has("weekend") {
            // On Sunday only one day of the weekend is left.
            let start = if today == 6 { 0 } else { 5 - today.min(5) };
            let length = if today == 6 { 1 } else { 2 };
            if has("nextend") { 12 - today..14 - today } else { start..start + length }
        } else if let Some(day) = found.name("day") {
            let day = DAYS.chars().position(|c| day.as_str().starts_with(c)).unwrap_or(6);
            let offset = match found.name("next").map(|n| n.as_str().matches('下').count()) {
                Some(weeks) => 7 * weeks + day - today,
                None => (day + 7 - today) % 7,
            };
            offset..offset + 1
        } else if has("whole") {
            if has("wholenext") { 7 - today..14 - today } else { 0..7 - today }
        } else if let Some(count) = found.name("count") {
            let count = "一二三四五六七八九十".chars().position(|c| count.as_str().starts_with(c)).map(|n| n + 1);
            let count = count.or(found["count"].parse().ok()).unwrap_or(2);
            1..count.clamp(1, 30) + 1
        } else if has("few") {
            0..3
        } else {
            // “今天” and “预报” say nothing about the day by themselves.
            report |= has("report");
            continue;
        };
        days = Some(days.map_or(range.clone(), |d| d.start.min(range.start)..d.end.max(range.end)));
    }
    // “预报” is also the word that marks the sentence as being about weather.
    let rest = WHEN.replace_all(
        text,
        |found: &regex::Captures| {
            if found.name("report").is_some() { "☀".to_string() } else { String::new() }
        },
    );
    let today_only = WHEN.captures_iter(text).any(|f| f.name("today").is_some());
    let days = days.or((report && !today_only).then_some(0..3));
    (days, rest.replace("☀☀", "☀").replace('☀', "天气").replace('♨', "气温"))
}

pub fn weather_ask(text: &str, today: usize) -> Option<WeatherAsk> {
    if !is_weather_request(text) {
        return None;
    }
    let (days, rest) = weather_days(text, today);
    Some(match weather_city(&rest) {
        None => WeatherAsk::Unclear,
        Some(city) => WeatherAsk::City(city, days),
    })
}

/// Whether the answer to a question about the weather is yes or no.
pub fn asks_for_rain(text: &str) -> bool {
    contains_any(text, &["下雨", "下雪", "降雨", "降雪", "有雨", "有雪", "带伞"])
}

/// The days a question handled by a model is about.
pub fn asked_days(text: &str, today: usize) -> Option<Range<usize>> {
    weather_days(text, today).0
}

// ------------------------------------------------------------------ time

pattern!(
    TIME_ASK,
    r"^(?:请问|请|告诉我|你知道|现在|当前|今天|今儿|是)*(?:(?P<time>几点(?:钟)?(?:几分)?|什么时间|什么时候|时间(?:是多少)?)|(?P<date>几号|几月几号|几月几日|多少号|什么日子|日期(?:是多少)?)|(?P<day>星期几|周几|礼拜几))(?:了|啊|呀|呢|吗)*$"
);

/// What the clock or the calendar answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeAsk {
    Time,
    Date,
    Weekday,
}

pub fn time_ask(text: &str) -> Option<TimeAsk> {
    let text = FOLLOW_NOISE.replace_all(text, "");
    let found = TIME_ASK.captures(&text)?;
    // “什么时候” alone is a question about something else.
    if found.name("time").is_some_and(|t| t.as_str() == "什么时候" || &*text == "时间") {
        return None;
    }
    Some(match (found.name("time"), found.name("date")) {
        (Some(_), _) => TimeAsk::Time,
        (_, Some(_)) => TimeAsk::Date,
        _ => TimeAsk::Weekday,
    })
}

// ---------------------------------------------------------------- quotes

pattern!(QUOTE_NOISE, r"[\s，。！？?,!]");
pattern!(
    QUOTE_ASK,
    r"^(?:请问|请|帮我|查询|查一下|查查|告诉我|看看|今天|现在|当前|最新|的)*(.{1,50}?)(?:现在|今天|当前|最新|的|价格|行情|报价|股价|是多少|多少钱|多少|涨跌幅|怎么样)+$"
);
pattern!(QUOTE_CUE, r"价格|行情|报价|股价|多少|涨跌幅");

/// The asset an unambiguous price question asks about.
pub fn quote_label(text: &str) -> Option<String> {
    let text = QUOTE_NOISE.replace_all(text, "").to_lowercase();
    let found = QUOTE_ASK.captures(&text).filter(|_| QUOTE_CUE.is_match(&text))?;
    Some(found[1].to_string())
}

// ---------------------------------------------------------------- memory

pattern!(REMEMBER_LEAD, r"^\s*(?:(?:请你|请|麻烦你|麻烦|帮我|给我|你要|你得|一定要|你|要)\s*)*");
pattern!(REMEMBER_GAP, r"^[：:,，\s]*");
pattern!(CALL_ME, r"^(?:请|你)?(?:以后|今后|从现在开始)(?:请|你|就|都)*叫我([\w·]{1,20})[。！!]*$");

/// The fact in an explicit request to remember something. Empty when the user
/// asks to remember without saying what; `None` for any other sentence.
pub fn fact_text(transcript: &str) -> Option<String> {
    let text = transcript.trim();
    if let Some(found) = CALL_ME.captures(text) {
        return Some(format!("以后叫我{}", &found[1]));
    }
    let lead = REMEMBER_LEAD.find(text)?.end();
    for verb in ["记住一下", "记住", "记一下", "记下来", "记下", "记好", "记着"] {
        let Some(rest) = text[lead..].strip_prefix(verb) else { continue };
        // “记住了吗” or “记住什么” is a question about earlier requests.
        let question = ["吗", "么", "了吗", "了么", "了没", "没有", "什么", "哪些"];
        if question.iter().any(|q| rest.starts_with(q)) {
            continue;
        }
        let rest = &rest[REMEMBER_GAP.find(rest).map_or(0, |m| m.end())..];
        return Some(rest.trim_matches([' ', '\t', '\r', '\n', '。', '！', '!']).to_string());
    }
    None
}

pub fn is_remember_request(transcript: &str) -> bool {
    fact_text(transcript).is_some()
}

pattern!(SLOT_NAME, r"^(?:我叫|我的名字(?:是|叫)|我的姓名是)[\w·]{1,20}$");
pattern!(SLOT_NICKNAME, r"^(?:以后叫我|我的昵称是|请叫我|我的称呼是)[\w·]{1,20}$");
pattern!(SLOT_HOME, r"^(?:我(?:现在)?住在|我的居住地是|我的常住地是)[^，,。！？!?]{1,32}$");
pattern!(SLOT_BIRTHDAY, r"^我的生日是[^，,。！？!?]{1,24}$");

/// Facts of the same kind replace each other.
pub fn fact_slot(fact: &str) -> Option<u8> {
    [&*SLOT_NAME, &*SLOT_NICKNAME, &*SLOT_HOME, &*SLOT_BIRTHDAY].iter().position(|p| p.is_match(fact)).map(|i| i as u8)
}

// --------------------------------------------------------------- replies

/// Compare transcripts without spaces, punctuation or case.
pub fn transcript_key(text: &str) -> String {
    let noise = ['，', '。', '！', '？', '、', ',', '?', '!', '：', ':'];
    text.chars().filter(|c| !c.is_whitespace() && !noise.contains(c)).collect::<String>().to_lowercase()
}

/// Remove an exact leading question when an answer follows it.
pub fn remove_opening_echo(transcript: &str, reply: &str) -> String {
    let lower = transcript.to_lowercase();
    if contains_any(&lower, &["复述", "重复", "朗读", "跟我读", "念一遍", "原话", "repeat"]) {
        return reply.to_string();
    }
    let ends = ['，', '。', '！', '？', '!', '?', '：', ':', '；', ';', ' ', '\t', '\r', '\n'];
    let question = transcript.trim().trim_end_matches(ends);
    if question.chars().count() < 3 {
        return reply.to_string();
    }
    let separator = |c: char| c.is_whitespace() || ends.contains(&c);
    if let Some(rest) = reply.trim_start().strip_prefix(question)
        && rest.starts_with(separator)
    {
        let rest = rest.trim_start_matches(separator).trim();
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    reply.to_string()
}

pattern!(PARAGRAPH, r"\n\s*\n");

/// Drop Markdown marks and paragraphs a model repeated.
pub fn clean_reply(content: &str) -> String {
    let content: String = content.trim().chars().filter(|c| !matches!(c, '*' | '#' | '`')).collect();
    let mut kept: Vec<&str> = Vec::new();
    for paragraph in PARAGRAPH.split(&content) {
        if kept.last().is_none_or(|last| last.trim() != paragraph.trim()) {
            kept.push(paragraph);
        }
    }
    kept.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_of_a_forecast() {
        // A Thursday.
        for (text, days, city) in [
            ("上海明天天气怎么样", Some(1..2), "上海"),
            ("明天会下雨吗", Some(1..2), ""),
            ("后天北京冷不冷", Some(2..3), "北京"),
            ("大后天天气如何", Some(3..4), ""),
            ("昆山周末天气怎么样", Some(2..4), "昆山"),
            ("下周一上海天气", Some(4..5), "上海"),
            ("周三天气怎么样", Some(6..7), ""),
            ("星期四的天气怎么样", Some(0..1), ""),
            ("下周天气怎么样", Some(4..11), ""),
            ("未来三天天气怎么样", Some(1..4), ""),
            ("未来10天上海天气如何", Some(1..11), "上海"),
            ("明天和后天天气怎么样", Some(1..3), ""),
            ("播报一下天气预报", Some(0..3), ""),
            ("今天天气预报怎么样", None, ""),
            ("今天天气怎么样", None, ""),
            ("苏州今天气温多少", None, "苏州"),
            ("上海天气", None, "上海"),
            ("今天气温多少度", None, ""),
            ("我们这里明天天气怎么样", Some(1..2), ""),
            ("气温是多少度上海", None, "上海"),
        ] {
            let ask = weather_ask(text, 3);
            let Some(WeatherAsk::City(found, range)) = ask else { panic!("{text} {ask:?}") };
            assert_eq!((range, found.as_str()), (days, city), "{text}");
        }
        assert_eq!(weather_ask("我明天不想出门", 3), None);
        // At the end of a week.
        assert_eq!(asked_days("周末天气", 6), Some(0..1));
        assert_eq!(asked_days("周末天气", 5), Some(0..2));
        assert_eq!(asked_days("下周末天气", 0), Some(12..14));
        assert_eq!(asked_days("下下周二", 0), Some(15..16));
    }

    #[test]
    fn questions_for_the_clock() {
        for (text, ask) in [
            ("现在几点了？", Some(TimeAsk::Time)),
            ("几点钟", Some(TimeAsk::Time)),
            ("今天几号", Some(TimeAsk::Date)),
            ("今天是星期几呀", Some(TimeAsk::Weekday)),
            ("今天星期几", Some(TimeAsk::Weekday)),
            ("飞机几点起飞", None),
            ("什么时候", None),
            ("时间", None),
        ] {
            assert_eq!(time_ask(text), ask, "{text}");
        }
    }

    #[test]
    fn music_sources_by_name() {
        assert_eq!(sourced_music_command("用QQ音乐播放晴天"), Some(("qq", "晴天".into())));
        assert_eq!(sourced_music_command("播放电台音乐之声"), Some(("radio", "音乐之声".into())));
        assert_eq!(sourced_music_command("从服务器放一首童年"), Some(("server", "童年".into())));
        assert_eq!(sourced_music_command("我想听广播"), Some(("radio", String::new())));
        assert_eq!(sourced_music_command("播放晴天"), None);
    }

    #[test]
    fn songs_can_be_steered() {
        use MusicAction::*;
        for (text, action, query) in [
            ("快进", Forward, "10"),
            ("快进三十秒", Forward, "30"),
            ("帮我快进一分钟", Forward, "60"),
            ("往前快进15秒钟。", Forward, "15"),
            ("快进半分钟吧", Forward, "30"),
            ("后退一下", Rewind, "10"),
            ("倒退二十五秒", Rewind, "25"),
            ("往回倒一点", Rewind, "10"),
            ("从头播放", Restart, ""),
            ("重新播放这首歌", Restart, ""),
            ("再放一遍", Restart, ""),
            ("切换音源", Switch, ""),
            ("换个音源吧", Switch, ""),
            ("切换到网易云", Switch, "netease"),
            ("换成 QQ 音乐", Switch, "qq"),
            ("把音源换成酷狗", Switch, "kugou"),
            ("切换到本地音乐", Switch, "local"),
            ("切到电台。", Switch, "radio"),
            ("切换到NAS音乐服务器", Switch, "server"),
            ("打开网易云音乐", Switch, "netease"),
        ] {
            assert_eq!(music_command(text), Some((action, query.to_string())), "{text}");
        }
        for text in
            ["快进是什么意思", "打开服务器", "切换到明天的天气", "后退到上一页", "换成人民币", "不要切换音源", "倒计时"]
        {
            assert_eq!(music_command(text), None, "{text}");
        }
        assert_eq!(sourced_music_command("打开电台"), Some(("radio", String::new())), "this one plays at once");
    }
}
