//! Requests for music: what to play, how to go on, and from where.

use std::sync::LazyLock;

use regex::Regex;

use super::{EDGE, NOISE, SCREEN_TAIL, SPACES, contains_any};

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
    let value = NOISE.replace_all(text, "").to_lowercase().replace("登陆", "登录");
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

// For `Next` and `Previous` the query is empty, or “radio” if a station is
// meant.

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

/// What may stand around a short wish without changing it.
pub(super) const BEFORE: &str = r"^(?:[，,、。\s]|嗯|呃|哎|诶|唉|哦|喂|那就|那|就|请|你|麻烦|帮忙|帮我|给我|能不能|可不可以|可以|能|我想|我要|想|要|再|直接|随便|快|好的|好|行|来|你好|谢谢|算了|行了|好了|可以了|够了|小爱同学|小爱)*";
pub(super) const AFTER: &str =
    r"(?:[，,。\s]|一下|下|吧|呗|啊|呀|哦|啦|了|嘛|吗|好吗|好不好|可以吗|行不行|谢谢你?|给我听听?|听听)*$";
const SONG: &str = r"(?:歌曲|歌儿|歌|曲子|曲|音乐|乐曲)";

// “暂停了吗” asks what is the case.
pattern!(ASKS_WHETHER, r"(?:了吗|了没|没有|没)[？?]?$");
pattern!(
    PAUSE,
    &format!(r"(?x){BEFORE}先?(?:(?:暂停|停一下|停一停)(?:播放)?{SONG}?|把?{SONG}先?(?:暂停|停一下|停一停)){AFTER}")
);
pattern!(
    RESUME,
    &format!(r"(?x){BEFORE}(?:继续(?:播放|播|放|听)?{SONG}?|(?:接着|恢复)(?:播放|播|放|听){SONG}?|恢复{SONG}){AFTER}")
);
pattern!(
    STOP,
    &format!(
        r"(?x){BEFORE}(?:停止
        | (?:关掉|关闭|关上|关了|停掉|停止|停了)(?:播放)?(?:{SONG}|播放)
        | 把?{SONG}(?:给我)?(?:关掉|关闭|关上|关了|关|停掉|停止|停下来|停了|停)
        | (?:不要|别)再?(?:播放|播|放|唱)(?:了|{SONG})+
        | 不想?听(?:{SONG}|了)+){AFTER}"
    )
);
// “换一首歌”, “下一首”, “放点别的”, “这首不好听，换一首”.
pattern!(
    NEXT,
    &format!(
        r"(?x){BEFORE}
        (?:(?:这一?首|这个|这)?{SONG}?(?:太|真|不太)?(?:难听|不好听|没意思|听腻|不喜欢|不想听)(?:这一?首|这个)?{SONG}?(?:了|啊)?[，,。\s]*)?
        (?:(?:切换到|切换|切到|切|换到|换成|换|跳到|跳|播放|播|放|听|到)?(?:下一?(?:首|曲|支)|另外?一首)的?{SONG}?
        | (?:切换|切|换|播放|放|听|跳)到?下一?个{SONG}?
        | (?:切换成?|切成?|更换成?|换成?)(?:一下|一|下|个|首|支|曲|点|些|别的|其他的?|其它的?|另外的?|新的)*{SONG}
        | (?:切换成?|切成?|更换成?|换成?)(?:一下|一|下|个|首|支|曲|点|些)*(?:首|别的|其他的|其它的|另外的|好听的|不错的)(?:一首|{SONG})?
        | (?:切换|更换|切|换)(?:一|个|位|别的|其他的?)*歌手
        | 把?(?:这|当前)(?:一?首|个)?{SONG}?(?:给我)?(?:换|切)(?:掉|了|一首|一下)?
        | (?:播放?|放|听|来)(?:一?(?:点|首|些|个))?(?:别的|其他的?|其它的?|另外的?)(?:一首)?{SONG}?
        | 再(?:来|放|播放?|听)一?首{SONG}?
        | 不想听(?:这|当前)一?首{SONG}?
        | 跳过(?:这|当前)?一?(?:首|支)?{SONG}?){AFTER}"
    )
);
pattern!(
    PREVIOUS,
    &format!(
        r"(?x){BEFORE}(?:
        (?:切换到|切换|切回到?|切到|切|换回到?|换到|换|跳回|跳到|回到|返回到?|退回到?|播放|播|放|听)?(?:上一?(?:首|曲|支)|前一首)的?{SONG}?
        | (?:切|换|播放|放|听|跳|回|退)(?:到|回)?上一?个{SONG}?
        | (?:切回|换回|回到|播放|放|听)(?:刚才|刚刚|之前|前面)的?那?首{SONG}?){AFTER}"
    )
);
// “这歌听过太多遍了，换掉” and “我不喜欢这个歌手，换一个”: a remark about what
// plays, and then the wish.
pattern!(
    REMARK,
    r"这|不好听|难听|不喜欢|不想听|听腻|听过|听烦|听够|没意思|别放|不要放|不要听|不适合|太吵|太闷|太慢|太快|老是|又是|还是|怎么"
);
pattern!(CHANGE, &format!(r"(?x){BEFORE}(?:(?:换|切)(?:掉|了|一换|一下|一个|个)?|跳过|下一个|来[个点]别的){AFTER}"));

/// What is said before a wish for another song at the end of a sentence.
fn before_change(text: &str) -> Option<&str> {
    let (before, wish) = text.rsplit_once(['，', ',', '。', '！', '!'])?;
    let wish = wish.trim_matches(EDGE);
    (!wish.is_empty() && (NEXT.is_match(wish) || CHANGE.is_match(wish))).then_some(before)
}

// “停一下，我接个电话”, but “换一首，周杰伦的” is a wish of its own.
pattern!(REASON, r"^(?:我|这|有人|有事|有?来?电话|来人|太|真|不好听|难听|不喜欢|听腻|没意思|吵|等)");

/// The wish before its reason.
fn before_reason(text: &str) -> Option<MusicAction> {
    let (wish, reason) = text.split_once(['，', ',', '。', '！', '!'])?;
    let reason = reason.trim().trim_matches(EDGE);
    let more =
        reason.ends_with('的') || contains_any(reason, &["想听", "要听", "然后", "再", "播", "放", "吗", "什么", "换"]);
    if more || reason.chars().count() > 14 || !REASON.is_match(reason) {
        return None;
    }
    let wishes: [(&Regex, MusicAction); 4] = [
        (&PAUSE, MusicAction::Pause),
        (&STOP, MusicAction::Stop),
        (&NEXT, MusicAction::Next),
        (&PREVIOUS, MusicAction::Previous),
    ];
    let wish = wish.trim_matches(EDGE);
    wishes.into_iter().find(|(pattern, _)| pattern.is_match(wish)).map(|(_, action)| action)
}

/// Whether somebody talks about what plays, and does not like it.
fn is_remark(text: &str) -> bool {
    let about_music = contains_any(text, &["歌", "曲", "听", "唱", "音乐", "放", "首", "吵", "闷", "节奏"]);
    about_music && text.chars().count() <= 30 && REMARK.is_match(text)
}

// “换个台” is about stations, “切换到电台” about the source.
const STATION: &str = r"(?:网络电台|电台|广播|频道|台)";
pattern!(
    NEXT_STATION,
    &format!(
        r"(?x){BEFORE}(?:
        (?:切换|更换|切|换)(?:一下|一|下|个|别的|其他的?|其它的?|另外的?|另)*{STATION}
        | (?:播放|放|听|来)(?:一下|一|个)*(?:别的|其他的?|其它的?|另外的?|另)(?:一|个)*{STATION}
        | (?:切换|切|换|跳)(?:到|成)(?:下|另|别|其他|其它)(?:一|个|的|外)*{STATION}
        | 下(?:一个?|个){STATION}){AFTER}"
    )
);
pattern!(
    PREVIOUS_STATION,
    &format!(r"(?x){BEFORE}(?:切换|切|换|跳|返)?(?:回到|回|到)?(?:上(?:一个?|个)|刚才(?:的|那个)*){STATION}{AFTER}")
);
// “播放一个音乐” and “随便放首歌” name nothing.
pattern!(
    ANY,
    &format!(
        r"(?x){BEFORE}(?:随便|随机|任意|随意)?
        (?:(?:播放|拨放|播|放)(?:一下)?(?:一|几|两|个|首|支|曲|段|些|点)*(?:(?:随便|任意|随机|好听|不错|什么)的?)?(?:一|个|首)*{SONG}?
        | (?:来|听|选|挑|点)(?:一下)?(?:一|几|两|个|首|支|曲|段|些|点)*(?:(?:随便|任意|好听|不错|什么)的?)?(?:首|{SONG})){AFTER}"
    )
);

pattern!(
    MUSIC_LEAD,
    r"^(?:请帮我|请给我|请|麻烦|帮我|给我|能不能|可不可以|可以|能|我要|我想|你直接|直接|你就|你给我|你|那就|那)+"
);
pattern!(MUSIC_PLAY, r"^(?:播放|拨放|放一首|放首|放点|放一下|放|来一首|来首)(.*)$");
// “换一首周杰伦的歌” names the next song.
pattern!(
    SWITCH_TO,
    &format!(r"(?x){BEFORE}(?:更换|切换|换|切)(?:成|到|为)?(?:一首|几首|一个|一下|首|个|点|些)*(?P<song>.+)$")
);
pattern!(NO_SONG, r"诗|词|封面|话题|说法|页|屏|源|模式|设备|音箱");
// Words that only begin like a request to play something.
pattern!(NOT_PLAYED, r"^放(?:松|心|假|学|弃|过|开|大|映|置|慢|手|下)");
// One can want to hear anything, so music has to be mentioned.
pattern!(LISTEN, r"^(?:[，,\s]|嗯|呃|那|就|现在)*我?(?:想要|想|要)听(?:一下|一首|首|点)?(.*(?:歌|音乐|曲|专辑|《).*)$");
pattern!(NOT_HEARD, r"歌词|歌名|歌单|谁|什么|故事|新闻|笑话|讲|说|唱得|介绍");
pattern!(MUSIC_FILLER, r"^(?:一首|几首|首|一下|一些|一点|点|些)");
// “音乐之声” is the name of a station.
pattern!(MUSIC_KIND, r"^(?:音乐|歌曲)([^之])");
pattern!(MUSIC_ASKED, r"(?:好吗|好不好|可以吗|行吗|谢谢你?|给我听听?|一下吧?)$");
pattern!(MUSIC_TAIL, r"(?:这首歌|这首歌曲|这首音乐|这首|的歌曲|的歌|歌曲|音乐|歌)吧?$");
// “国歌” and “儿歌” are words of their own.
pattern!(KIND_OF_SONG, r"(?:儿|情|老|新|国|校|军|红|民|山|恋|神|金|战|赞|圣|热|名)歌$");
// Only somebody who knows the conversation can tell which song this is.
pattern!(
    REFERS,
    r"你(?:之前|刚才|刚刚|上次)?(?:说|推荐|提到|选)|(?:之前|刚才|刚刚|上次)(?:的|那|说|推荐)|那(?:个|首)|推荐|别的|其他|其它|另外"
);

pub fn music_command(text: &str) -> Option<(MusicAction, String)> {
    let text = text.trim().trim_matches(EDGE);
    if ASKS_WHETHER.is_match(text) {
        return None;
    }
    let wishes: [(&Regex, MusicAction); 5] = [
        (&PAUSE, MusicAction::Pause),
        (&RESUME, MusicAction::Resume),
        (&STOP, MusicAction::Stop),
        (&NEXT, MusicAction::Next),
        (&PREVIOUS, MusicAction::Previous),
    ];
    if let Some((_, action)) = wishes.into_iter().find(|(wish, _)| wish.is_match(text)) {
        return Some((action, String::new()));
    }
    let stations = [(&*NEXT_STATION, MusicAction::Next), (&*PREVIOUS_STATION, MusicAction::Previous)];
    if let Some((_, action)) = stations.into_iter().find(|(wish, _)| wish.is_match(text)) {
        return Some((action, "radio".into()));
    }
    let wish = MUSIC_LEAD.replace(text, "");
    let wish = wish.trim();
    if let Some(found) = steering(wish) {
        return Some(found);
    }
    if contains_any(text, &["能不能播放", "可以播放吗", "会播放吗", "为什么", "怎么播放"]) || NOT_PLAYED.is_match(wish)
    {
        return None;
    }
    if let Some(action) = before_reason(text) {
        return Some((action, String::new()));
    }
    if let Some(before) = before_change(text) {
        return if is_remark(before) { Some((MusicAction::Next, String::new())) } else { music_command(before) };
    }
    if ANY.is_match(text) {
        return Some((MusicAction::Play, String::new()));
    }
    let name = song_name(&wanted_song(text, wish)?);
    (!REFERS.is_match(&name)).then_some((MusicAction::Play, name))
}

/// What somebody wants to hear, as it was said.
fn wanted_song(text: &str, wish: &str) -> Option<String> {
    if let Some(found) = MUSIC_PLAY.captures(wish) {
        return Some(found[1].to_string());
    }
    if let Some(found) = LISTEN.captures(text).filter(|found| !NOT_HEARD.is_match(&found[1])) {
        return Some(found[1].to_string());
    }
    if !contains_any(text, &["歌", "曲", "音乐", "首", "《", "唱"]) {
        return None;
    }
    let found = SWITCH_TO.captures(text)?;
    let song = found["song"].trim_matches(EDGE);
    if NOT_HEARD.is_match(song) || NO_SONG.is_match(song) {
        return None;
    }
    // “换一首周杰伦的”
    Some(if is_mood(song) { song } else { song.trim_end_matches('的') }.to_string())
}

/// The name without the words around it.
fn song_name(said: &str) -> String {
    let marks = ['《', '》', '"', '\'', ' ', '，', ','];
    let name = MUSIC_ASKED.replace(said.trim(), "");
    let name = MUSIC_FILLER.replace(name.trim().trim_matches(marks), "");
    let name = MUSIC_KIND.replace(name.trim(), "$1");
    let name = if KIND_OF_SONG.is_match(&name) { name } else { MUSIC_TAIL.replace(name.trim(), "") };
    name.trim().trim_matches(marks).to_string()
}

pub(super) const MOODS: &str = "轻松|轻快|活泼|愉快|愉悦|舒缓|舒服|舒心|安静|宁静|平静|轻柔|温柔|温暖|温馨|欢快|欢乐|开心|快乐|高兴|喜庆|\
    伤感|悲伤|忧伤|难过|深情|抒情|浪漫|动感|激情|激昂|励志|振奋|治愈|疗愈|放松|助眠|催眠|怀旧|热闹|热血|劲爆|嗨|燃|提神|空灵|慵懒|\
    好听|节奏感?强|节奏快|节奏慢|有节奏感?|有活力|有力量";
pub(super) const KINDS: &str = "经典|流行|古典|民谣|摇滚|爵士|电子|嘻哈|说唱|乡村|圣诞|抖音|网络|热门|最新|最火|中文|英文|粤语|华语|国语|日语|日文|\
    韩语|韩文|外语|外国|欧美|老|新|儿童|纯音乐|轻音乐";
pattern!(
    MOOD,
    &format!(
        r"(?x)^(?:适合|能让|让人|可以让)
        | ^(?:(?:比较|稍微|更|很|最|有点|一些|一点)*(?:{MOODS}|{KINDS})(?:一点|点儿?|一些|些)?(?:的|又|和|而且?|、|，)*)+
          (?:音乐|歌曲|[儿情老新热金]?歌儿?|金曲|曲子|旋律)?$
        | ^[儿情老新热]歌$"
    )
);
// 《安静》 and 《温柔》 are songs.
pattern!(ONE_WORD, &format!("^(?:{MOODS})$"));

/// Whether a query is a mood and no name. A model finds a song that fits.
pub fn is_mood(query: &str) -> bool {
    MOOD.is_match(query) && !ONE_WORD.is_match(query)
}

pattern!(
    NAMED,
    r"(?:(?:推荐|播放|试听|放|听|是|唱|来自|比如|例如|像|选|挑|换成|换到|换|来)(?P<who>[^《》，。！？,!?\s你]{1,20}?)的?)?《(?P<song>[^《》]{1,40})》?(?:[（(](?P<by>[^（）()]{1,20})[）)])?"
);

/// The song a sentence is about: “正在播放周杰伦的《晴天》” → “周杰伦 晴天”.
pub fn named_song(sentence: &str) -> Option<String> {
    let found = NAMED.captures(sentence)?;
    let who = found.name("who").map_or("", |who| who.as_str());
    // “圣诞歌曲《…》” names no singer.
    let who = who.trim_start_matches("一首").trim_start_matches('首');
    let who = if contains_any(who, &["歌", "曲", "音乐", "这首", "那首"]) { "" } else { who };
    // “《千千阙歌》（陈慧娴）”
    let by = found.name("by").map_or("", |by| by.as_str());
    let by = if contains_any(by, &["版", "曲", "歌", "ive"]) { "" } else { by };
    let who = if who.is_empty() { by } else { who };
    Some(format!("{who} {}", &found["song"]).trim().to_string())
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
pub(super) fn spoken_number(text: &str) -> Option<f64> {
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
pub(super) fn source_named(name: &str) -> &'static str {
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
pattern!(SOURCED_BEFORE, &format!(r"(?i)^(?:用|在|从)?\s*({SOURCES})(?:上|里)?\s*(?:随便|随机)?\s*({PLAY})(.*)$"));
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

pattern!(REFUSAL, r"不要|不用|别再|不想|不许|取消");
// “怎么都这么闷，来点欢快的” only begins like a question.
pattern!(ASKS_WHY, r"(?:为什么|为啥|怎么)(?:要|能|才能|可以|会|又|老是|总是|去|来)*(?:播|放|换|切|听|停|暂停|点)");
// “不想听中文歌了，换一首” refuses one thing to get another.
pattern!(WANTS_OTHER, r"换|切|下一|别的|其他|其它|另外|来[一首点个]|放[一首点个]");
pattern!(KEEPS, r"(?:不要|不用|别再|不想|不许|取消)(?:再|给我|帮我|随便)*(?:换|切|放|播|跳|来)");
// “怎么没播放” and “不要听这首” want something to be done.
pattern!(COMPLAINT, r"(?:怎么|为什么|为啥).{0,4}(?:没|不|还是)|不(?:想|要|喜欢)再?(?:听|放|播放?)?(?:这|当前)");

/// Whether the user's own words support a playback action chosen by a model.
pub fn music_action_supported(action: MusicAction, text: &str) -> bool {
    let words: &[&str] = match action {
        MusicAction::Play => &[
            "播",
            "放",
            "听",
            "歌",
            "音乐",
            "曲",
            "电台",
            "广播",
            "来一首",
            "来点",
            "来首",
            "来个",
            "换",
            "整点",
            "整个",
            "嗨",
            "唱",
        ],
        MusicAction::Pause => &["暂停", "停一下", "先停"],
        MusicAction::Stop => &["停止", "关闭音乐", "关掉", "别放了", "停了", "关了", "不听"],
        MusicAction::Resume => &["继续", "恢复播放", "接着"],
        MusicAction::Next => {
            &["下一", "下首", "切", "换", "跳过", "别的", "其他", "不好听", "难听", "不喜欢", "不想听", "还是这首"]
        }
        MusicAction::Previous => &["上一", "上首", "前一首", "刚才那首", "刚刚那首"],
        MusicAction::Forward => &["快进", "往前", "跳过", "前进"],
        MusicAction::Rewind => &["后退", "快退", "倒", "退回"],
        MusicAction::Restart => &["从头", "重头", "重新", "再放", "再听"],
        MusicAction::Switch => &["音源", "切", "换", "改用", "改成", "打开"],
    };
    contains_any(text, words)
}

/// Whether a sentence may have to do with music at all.
pub fn may_mean_music(text: &str) -> bool {
    contains_any(text, &["这个", "刚才"]) || may_be_a_command(text)
}

/// Whether a sentence has words that people use to control music.
pub fn may_be_a_command(text: &str) -> bool {
    contains_any(text, &["首", "声", "音量", "吵"])
        || MusicAction::ALL.into_iter().any(|action| music_action_supported(action, text))
}

/// Whether the user does not want music, or only asks about it.
pub fn refuses(text: &str) -> bool {
    let instead = WANTS_OTHER.is_match(text) && !KEEPS.is_match(text);
    !COMPLAINT.is_match(text) && (ASKS_WHY.is_match(text) || REFUSAL.is_match(text) && !instead)
}
