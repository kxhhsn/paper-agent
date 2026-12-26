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
pattern!(NOISE, r"[\s，。！？、,.!?；;：:]");
pattern!(
    SCREEN_LEAD,
    r"^(?:嗯|呃|啊|那|那个|好|好的|请你|你帮我|你给我|请|你|麻烦|帮我|给我|能不能帮我|可以帮我|能否帮我|[,，])+"
);
pattern!(SCREEN_ITSELF, r"^(?:让|把|在)?(?:屏幕|墨水屏|显示屏)(?:上|里)?");
pattern!(
    SCREEN_LOCK,
    r"(?x)^(?:(?:让|把|将)?(?:屏幕|墨水屏))?(?:进入|切换到|切到|打开|开启|显示)?
        (?:锁屏|锁定|息屏|熄屏|待机|休眠|屏保)(?:状态|模式|页面|界面|画面|屏幕)?(?:一下)?(?:吧)?$
    | ^(?:把|将)?(?:屏幕|墨水屏)(?:关掉|关闭|关了|关上|锁上|锁住)(?:吧)?$
    | ^(?:关掉|关闭|关上|锁住)(?:屏幕|墨水屏)(?:吧)?$"
);
pattern!(SCREEN_TAIL, r"(?:一下)?(?:吧|好吗|好不好|可以吗)?$");
pattern!(SCREEN_OPEN, r"^(?:打开|进入|切换到|切到|显示|回到|返回)(.+)$");
pattern!(SCREEN_SHOW, r"^把(.+?)(?:打开|显示出来|切出来)$");

/// Dashboard actions with the sentence that confirms them.
pub fn screen_command(text: &str) -> Option<(&'static [&'static str], String)> {
    let text = SPACES.replace_all(text, "");
    let text = text.trim_matches(['，', '。', '！', '？', '、', ',', '.', '!', '?', '；', ';', '：', ':', ' ']);
    let text = SCREEN_LEAD.replace(text, "");
    if SCREEN_LOCK.is_match(&text) {
        // E-paper has no light to switch off. It shows the time instead.
        return Some((&["open_clock"], "好的，已显示时钟。".into()));
    }
    let text = SCREEN_ITSELF.replace(&text, "");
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
        "日历" | "日历页面" | "月历" | "日历页" => (&["open_calendar"], "日历"),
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

/// A wish about the device that needs no model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceAsk {
    /// Show the weather of a city or a price. Whether there is one of this
    /// name has to be found out.
    Show {
        page: &'static str,
        name: String,
        /// The answer should tell it as well.
        tell: bool,
    },
    Volume(Loudness),
    /// Hear the music on the NOTE4, or on this computer, and maybe begin now.
    Place {
        note: bool,
        play: bool,
    },
    /// Which stations there are.
    Stations,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loudness {
    Up,
    Down,
    Mute,
    Unmute,
    To(u8),
}

const LOUD: &str = "音量|声音|音乐声|音乐的声音|音乐";
const BIT: &str = "一点儿|一点|点儿|点|一些|些|一下";
pattern!(DEVICE_LEAD, r"^(?:嗯|呃|啊|请|你|麻烦|帮我|给我|能不能|可以|再|稍微|把|将|[,，])+");
pattern!(DEVICE_TAIL, r"(?:一下)?(?:吧|好吗|好不好|可以吗|行吗|谢谢)?$");
pattern!(
    LOUDER,
    &format!(
        r"(?x)^(?:{LOUD})(?:再|稍微|给我)?(?:调|开|放|弄|加|增|提|变)?(?:大|高|响)(?:{BIT})?$ | ^(?:{LOUD})(?:增加|增大|加大|提高|加)$
        | ^(?:调大|调高|加大|增大|提高|增加|放大|开大)(?:{BIT})?(?:{LOUD})$ | ^大(?:点|一点)?声(?:{BIT})?$ | ^(?:{LOUD})太(?:小|低|轻)了?$"
    )
);
pattern!(
    QUIETER,
    &format!(
        r"(?x)^(?:{LOUD})(?:再|稍微|给我)?(?:调|开|放|弄|减|降|变)?(?:小|低|轻)(?:{BIT})?$ | ^(?:{LOUD})(?:减小|降低|减少|减)$
        | ^(?:调小|调低|减小|降低|减少|关小)(?:{BIT})?(?:{LOUD})$ | ^(?:小|轻)(?:点|一点)?声(?:{BIT})?$ | ^(?:{LOUD})太(?:大|响|吵|高)了?$"
    )
);
pattern!(
    LOUDNESS,
    r"^(?:音量|声音)(?:调|设|开|调整|设置|改)?(?:到|成|为)?(?:百分之)?(?P<level>\d{1,3}|[一二两三四五六七八九十]{1,3}|一?百|一半|最大|最小)(?:%)?$"
);
pattern!(MUTE, r"^(?:静音|开启静音|打开静音|声音关掉|声音关闭|关掉声音|关闭声音)$");
pattern!(UNMUTE, r"^(?:取消静音|关闭静音|解除静音|打开声音|恢复声音|声音打开)$");
pattern!(
    PLACE,
    r"(?ix)^(?:音乐|歌|声音)?(?:用|在|换到|切换到|切到|改用|改到|改成|改为|转到|换成|换回|切回|回到|让)
        (?:(?P<note>note\s*(?:4|四)|诺特\s*(?:4|四))|电脑音箱|电脑|音箱|蓝牙音箱)(?:上|里)?(?:来)?
        (?P<play>播放音乐|播放|播音乐|播|放音乐|放歌|放)?$"
);
pattern!(STATIONS, r"电台|频道|广播");
pattern!(HOW_MANY, r"几个|哪些|多少个|多少|列表|都有什么|有什么");
pattern!(
    SHOW,
    r"(?x)^(?P<screen>(?:让|在)?(?:屏幕|墨水屏)(?:上|里)?)?
        (?:打开|显示|切换到|切到|调到|翻到|转到|进入|看一下|看看|看)
        (?:(?P<first>行情|天气)(?:页面|页|界面)?(?:并且|并|然后|再|，|,)*(?:打开|显示|切换到|切到|调到|翻到|看)?)?
        (?P<name>.{1,20}?)(?:的)?(?P<kind>行情|股票|价格|走势|股价|天气预报|天气|页面|页)*$"
);

/// What a short sentence asks of the device.
pub fn device_ask(text: &str) -> Option<DeviceAsk> {
    let text = SPACES.replace_all(text, "");
    let text = text.trim_matches(['，', '。', '！', '？', '、', ',', '.', '!', '?', '；', ';']);
    let asks = text.chars().count() <= 16 && STATIONS.is_match(text) && HOW_MANY.is_match(text);
    if asks && !contains_any(text, &["为什么", "怎么"]) {
        return Some(DeviceAsk::Stations);
    }
    let text = DEVICE_LEAD.replace(text, "");
    let text = DEVICE_TAIL.replace(&text, "");
    let volume = match () {
        _ if MUTE.is_match(&text) => Some(Loudness::Mute),
        _ if UNMUTE.is_match(&text) => Some(Loudness::Unmute),
        _ if LOUDER.is_match(&text) => Some(Loudness::Up),
        _ if QUIETER.is_match(&text) => Some(Loudness::Down),
        _ => LOUDNESS.captures(&text).and_then(|found| {
            let level = match &found["level"] {
                "一半" => 50.0,
                "最大" | "百" | "一百" => 100.0,
                "最小" => 5.0,
                number => spoken_number(number)?,
            };
            (level <= 100.0).then_some(Loudness::To(level as u8))
        }),
    };
    if let Some(volume) = volume {
        return Some(DeviceAsk::Volume(volume));
    }
    if let Some(found) = PLACE.captures(&text) {
        let (note, play) = (found.name("note").is_some(), found.name("play").is_some());
        // “在电脑上” alone may be the answer to anything.
        let clear = play || !text.starts_with(['用', '在', '让']);
        return clear.then_some(DeviceAsk::Place { note, play });
    }
    let found = SHOW.captures(&text)?;
    let kind = found.name("kind").map_or("", |kind| kind.as_str());
    // “看一下黄金的价格” is answered; on the screen it is also shown.
    let looks = text.contains('看') && found.name("screen").is_none();
    let page = match (found.name("first").map(|f| f.as_str()), kind) {
        _ if looks => return None,
        (Some("天气"), _) | (None, "天气" | "天气预报") => "weather",
        (Some(_), _) | (None, "行情" | "股票" | "价格" | "走势" | "股价") => "quotes",
        (None, _) => "",
    };
    let name = found["name"].trim_matches(['，', ',', '的']).to_string();
    Some(DeviceAsk::Show { page, name, tell: found.name("screen").is_some() && text.contains('看') })
}

// ----------------------------------------------------------------- music

mod music;
mod talk;
mod wish;

use music::spoken_number;
pub use music::{
    FollowUp, MusicAction, follow_up, is_mood, may_be_a_command, may_mean_music, music_action_supported, music_command,
    named_song, refuses, sourced_music_command,
};
pub use talk::{
    accepted_song, asks_about_before, asks_about_music, asks_for_abilities, asks_for_words, claims_action, claims_data,
    claims_music, continues_music, continues_words, is_question, is_small_talk, means_one, mentions_music,
    offers_music, wants_data, whole_question,
};
pub use wish::{Tongue, Wish, open_wish, short_command, tongue};

/// The same for other changes a model may choose. Opening a page does no harm.
pub fn device_action_supported(name: &str, text: &str) -> bool {
    let words: &[&str] = match name {
        "volume" => &["音量", "声", "静音", "响", "吵", "听不", "安静"],
        "music_place" => &["播", "放", "听", "音乐", "歌", "音箱", "喇叭", "声音"],
        _ => &["源", "来源", "接口", "数据", "换", "用"],
    };
    contains_any(text, words)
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
    let text = NOISE.replace_all(text, "");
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

/// Whether a model only wrote that it has nothing to say.
pub fn is_nothing(reply: &str) -> bool {
    let reply = reply.trim();
    let bare = reply.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let framed = bare.len() < reply.len();
    match bare.as_str() {
        "" | "empty" | "null" | "none" | "nil" | "n/a" | "no response" | "empty response" => true,
        "空" | "无" | "空白" | "无内容" | "无回答" | "无回复" => {
            framed && !reply.ends_with(['。', '！', '!'])
        }
        _ => false,
    }
}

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

/// Drop marks, pictures and paragraphs a model repeated.
pub fn clean_reply(content: &str) -> String {
    let content = crate::ai::stream::plain(content.trim()).trim().to_string();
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
    fn the_device_understands_short_wishes() {
        use DeviceAsk::*;
        let show = |page, name: &str, tell| Some(Show { page, name: name.into(), tell });
        let place = |note, play| Some(Place { note, play });
        for (text, ask) in [
            ("音量大一点", Some(Volume(Loudness::Up))),
            ("把声音调大一点。", Some(Volume(Loudness::Up))),
            ("帮我大点声", Some(Volume(Loudness::Up))),
            ("声音太小了", Some(Volume(Loudness::Up))),
            ("调低音量", Some(Volume(Loudness::Down))),
            ("小声点", Some(Volume(Loudness::Down))),
            ("音乐声小一点吧", Some(Volume(Loudness::Down))),
            ("音量调到30", Some(Volume(Loudness::To(30)))),
            ("把音量调到百分之五十", Some(Volume(Loudness::To(50)))),
            ("声音开到最大", Some(Volume(Loudness::To(100)))),
            ("静音", Some(Volume(Loudness::Mute))),
            ("取消静音", Some(Volume(Loudness::Unmute))),
            ("在 NOTE4 上播放", place(true, true)),
            ("换到note 4播放", place(true, true)),
            ("用电脑播放音乐", place(false, true)),
            ("切回电脑音箱", place(false, false)),
            ("在电脑上", None),
            ("电台有几个频道", Some(Stations)),
            ("收藏了哪些电台？", Some(Stations)),
            ("打开行情页面并调到比特币页面。", show("quotes", "比特币", false)),
            ("切换到北京的天气", show("weather", "北京", false)),
            ("显示黄金走势", show("quotes", "黄金", false)),
            ("嗯，屏幕看一下上证指数。", show("", "上证指数", true)),
            ("看一下上证指数", None),
            ("音量是什么意思", None),
            ("今天过得怎么样", None),
            ("声音怎么这么小", None),
        ] {
            assert_eq!(device_ask(text), ask, "{text}");
        }
        for text in ["屏幕进入锁屏状态。", "锁屏", "让屏幕待机", "把屏幕关掉", "进入待机模式吧"]
        {
            assert_eq!(screen_command(text).map(|(actions, _)| actions), Some(&["open_clock"][..]), "{text}");
        }
        assert_eq!(screen_command("屏幕打开天气").map(|(actions, _)| actions), Some(&["open_weather"][..]));
        assert_eq!(music_command("你直接播放《因为爱情》"), Some((MusicAction::Play, "因为爱情".into())));
    }

    #[test]
    fn a_model_may_say_that_it_says_nothing() {
        for text in ["[Empty]", "", "  ", "(empty)", "null", "[无]", "……", "None."] {
            assert!(is_nothing(text), "{text}");
        }
        for text in ["无。", "好", "Empty 是空的意思", "没有"] {
            assert!(!is_nothing(text), "{text}");
        }
    }

    #[test]
    fn songs_are_changed_in_many_words() {
        use MusicAction::*;
        let all = [
            (
                Next,
                "下一首 下一首。 下首 下一首歌。 换一首 换一首歌。 换一首歌曲 换首歌 换歌 切歌 切换歌曲 切换音乐 换个歌 换首别的 换别的歌 \
                 换其他歌曲 换成别的歌 换一首别的歌吧 再换一首 帮我换一首歌 能不能换一首歌 嗯，换一首歌。 那换一首吧 播放下一首 \
                 放下一首歌 切到下一首 切换到下一首 跳到下一首歌 播放下一个 下一曲 听别的歌 放点别的 放点其他音乐 来点别的音乐吧 \
                 再来一首 再放一首歌 跳过 跳过这首歌 跳过这一首 不想听这首 不想听这首歌了，换一首 这首不好听，换一首歌 \
                 这首歌难听，切歌 另外一首 换一首好吗 可以换一首歌吗 \
                 这歌我听过太多遍了，换掉 我不喜欢这个歌手，换一个 这个太吵了，换一首吧 别放这个了，放点别的吧 换一首好听的 换个歌手 \
                 怎么还是这首，换一首 小爱同学，换一首歌 把这首换掉 把这首歌切掉吧 随便换一首别的 \
                 换一首，这首不好听 下一首，这个太吵了",
            ),
            (
                Previous,
                "上一首 上首 上一首歌。 播放上一首 放上一首歌 切回上一首 回到上一首 上一曲 前一首 放刚才那首歌 切回刚才那首",
            ),
            (
                Pause,
                "暂停 暂停音乐 音乐暂停 先暂停一下 停一下，我接个电话 先停一下音乐，有人来了 暂停一下吧 停一下音乐 把音乐暂停 歌曲暂停一下",
            ),
            (Resume, "继续 继续播放 继续放歌 接着放 恢复播放 恢复音乐 继续播放音乐吧"),
            (
                Stop,
                "停止 停止播放 停止播放音乐 关闭音乐 关掉音乐 音乐关了 把音乐关掉 音乐停掉 别放了 别再放了 不要放歌了 不听了 不想听了 不想听歌",
            ),
            (
                Play,
                "播放 播放音乐 播放一个音乐。 播放一首歌 放首歌 放歌 来首歌 来一首 来点音乐 听歌 我想听歌 我想听音乐 随便放一首 随便来首歌 \
                 播放任意一首歌 放点好听的 放点好听的歌 播放一段音乐 播放一首歌给我听 点首歌吧",
            ),
        ];
        for (action, texts) in all {
            for text in texts.split_whitespace() {
                assert_eq!(music_command(text), Some((action, String::new())), "{text}");
            }
        }
        for (text, song) in [
            ("播放一个人", "一个人"),
            ("播放一生所爱", "一生所爱"),
            ("播放晴天好吗", "晴天"),
            ("帮我放一首童年", "童年"),
            ("我想听周杰伦的歌", "周杰伦"),
            ("想听《晴天》", "晴天"),
            ("播放忘了吧", "忘了吧"),
            ("播放下一站天后", "下一站天后"),
            ("放点轻松的音乐", "轻松的"),
            ("换一首周杰伦的歌", "周杰伦"),
            ("我想听周杰伦的歌，换一个", "周杰伦"),
            ("换一首，周杰伦的", "周杰伦"),
            ("换一首轻松点的", "轻松点的"),
            ("帮我换成《晴天》", "晴天"),
            ("换首邓紫棋的光年之外", "邓紫棋的光年之外"),
            ("能不能放一首经典点的老歌", "经典点的老歌"),
            ("播放国歌", "国歌"),
            ("放一首儿歌", "儿歌"),
        ] {
            assert_eq!(music_command(text), Some((Play, song.into())), "{text}");
        }
        for text in "暂停了吗 音乐停了没有 换个音乐源是什么意思 换一首诗 换一个 放心吧 放松一下 我想听故事 我想听一下黄金的价格 \
            我想听听你的意见 我想听这首歌的歌词 播放你之前推荐的那首歌 播放刚才说的歌 放首别的周杰伦的歌 不要换歌 下一站在哪里 \
            上一首歌是谁唱的 下一首是什么歌 为什么不能换歌 \
            这个接口不好用，换一个 换个话题 不喜欢这个城市，换一个 换成深色模式 暂停，然后告诉我天气 继续，刚才说到哪了 把这个换成蓝色 下台 上台 放下 别换歌 换一个 今天换了发型 我想换工作 切菜 切蛋糕 来一份外卖"
            .split_whitespace()
        {
            assert_eq!(music_command(text), None, "{text}");
        }
        for text in "换电台 换台 换个台 换一个电台。 切换电台 换个频道 换到别的台 听别的电台 下一个台 下一台 下个频道 再换个台吧"
            .split_whitespace()
        {
            assert_eq!(music_command(text), Some((Next, "radio".into())), "{text}");
        }
        for text in "上一个台 上一个电台 切回上一个台 换回刚才的台".split_whitespace() {
            assert_eq!(music_command(text), Some((Previous, "radio".into())), "{text}");
        }
        for text in
            "轻松的 适合下雨天听的 欢快点的音乐 轻快活泼的音乐 安静的歌 比较伤感的 轻松愉快的英文歌 节奏感强的歌曲 英文歌 经典点的老歌 \
                 儿歌 英文 圣诞歌曲 流行音乐"
                .split_whitespace()
        {
            assert!(is_mood(text), "{text}");
        }
        for text in "周杰伦 安静 安静的力量 温柔 温柔的慈悲 快乐崇拜 好听的歌手 浪漫手机 新娘 老男孩 国歌 经典咏流传"
            .split_whitespace()
        {
            assert!(!is_mood(text), "{text}");
        }
    }

    #[test]
    fn a_model_may_only_act_for_the_user() {
        use MusicAction::*;
        for (text, action) in [
            ("这首不好听，放点轻松的。", Next),
            ("怎么还是这首歌", Next),
            ("怎么没播放？你不是帮我播放那首歌了吗？", Play),
            ("我不喜欢这首", Next),
            ("把刚才那首再放一遍", Previous),
            ("不想听中文歌了，换一首", Next),
            ("我不要听这种了，来点轻松的", Play),
            ("给我整个嗨的", Play),
            ("怎么都这么闷，给我整个欢快点的", Play),
        ] {
            assert!(music_action_supported(action, text) && !refuses(text), "{text}");
        }
        for text in [
            "不要放歌",
            "怎么播放音乐",
            "为什么要播放广告",
            "取消播放",
            "我不想听歌",
            "不用换歌了",
            "别再切歌了",
            "怎么换歌",
            "怎么才能换一首歌",
        ] {
            assert!(refuses(text), "{text}");
        }
        assert!(!music_action_supported(Stop, "播放晴天"));
        for (sentence, song) in [
            ("正在播放郭顶的《凄美地》。", Some("郭顶 凄美地")),
            ("正在为你播放圣诞歌曲《你最珍贵》，希望你喜欢", Some("你最珍贵")),
            ("我重试《你最珍贵》。", Some("你最珍贵")),
            ("给你挑一首李健的《贝加尔湖畔》吧。", Some("李健 贝加尔湖畔")),
            ("节奏感强一点的，比如周杰伦的《最伟大的作品》，或者《千里之外》。", Some("周杰伦 最伟大的作品")),
            ("那就换一首轻松点的，为您播放周杰伦的《听妈妈的话》。", Some("周杰伦 听妈妈的话")),
            ("好的，为你切换到下一首。", None),
        ] {
            assert_eq!(named_song(sentence).as_deref(), song, "{sentence}");
        }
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
