//! What sentences mean in the course of a conversation: short remarks after an
//! answer, and claims of a model that need not be true.

use std::sync::LazyLock;

use regex::Regex;

use super::{EDGE, NOISE, WEATHER_WORDS, contains_any, named_song, quote_label, weather_ask, weather_city};

// ------------------------------------------------------- claims of a model

pattern!(
    ACTS,
    r"(?x)(?:为|给|帮)(?:你|您|大家)(?:重新|再|开始|继续|马上)*(?:播放|放|播|换|切|暂停|停|关|调|打开)
    | (?:现在|马上|这就|立即|立刻|重新|开始|继续|恢复)(?:来|再|重新)*(?:播放|放歌|切换|切歌|换歌|换一首|重试)
    | 已经?(?:重新|成功|开始)*(?:播放|切换|切到|切歌|换成|换到|换了|换好|暂停|停止|关闭|关掉|打开|调到|调整|调高|调低|调大|调小|设置|设为|静音|恢复)
    | (?:我|来|再)(?:重试|试了|试一下|试着播)
    | (?:下面|接下来|随后|即将|开始|那就|就)(?:播放|播|放|听|来听|来一?首|换成|换上).{0,20}《
    | (?:请|一起)(?:欣赏|收听|听).{0,20}《
    | 》(?:来了|来啦|送给|献给)
    | (?:切换|播放|打开|设置|调整)(?:成功|好了|完成)
    | ^(?:音乐已|音量\s?\d|已)"
);
pattern!(PLAYS, r"(?:正在|现在)(?:播放|试听|放)");
// A question or a condition is an offer as a whole. Otherwise only a part of the
// sentence may be one, or tell that something did not work.
pattern!(ASKS, r"吗|要不|是否|需要我|如果|要是|的话|哪一?首|还是我|也行|也好|也可以|[？?]$");
pattern!(ONLY_TALKS, r"想听|可以|[能会](?:为|给|帮)|支持|没有|还没|未能|没能|不能|无法|失败");
pattern!(
    WEATHER_TOLD,
    r"(?x)(?:今天|今晚|明天|明早|明晚|后天|现在|目前|当前|周[一二三四五六日天末]|预报|预计).{0,24}(?:晴|阴|多云|[小中大暴阵]雨|有雨|下雨|有雪|下雪|气温)
    | 气温.{0,12}(?:\d|[零一二三四五六七八九十])"
);
pattern!(PRICE_TOLD, r"(?:现价|报价|最新价|价格|股价|点位|汇率|收于|上涨|下跌|涨了|跌了).{0,16}\d");

/// Whether somebody says that he does something, or has done it.
pub fn claims_action(text: &str) -> bool {
    any_part(text, &ACTS)
}

/// Whether somebody says that music plays.
pub fn claims_music(text: &str) -> bool {
    any_part(text, &PLAYS)
}

// They only begin like something that is done to the player.
pattern!(
    NEUTRAL,
    r"放松|放心|放假|放空|关心|关怀|关注|调节(?:一下)?(?:心情|情绪)|换(?:个|种|一个|一种)(?:话题|方式|角度|说法|心情)|停留"
);

fn any_part(text: &str, claim: &Regex) -> bool {
    let text = &NEUTRAL.replace_all(text, "");
    any_sentence(text, |sentence| {
        sentence.split(['，', ',', '：']).any(|part| claim.is_match(part) && !ONLY_TALKS.is_match(part))
    })
}

/// Whether somebody tells weather or prices, which change all the time.
pub fn claims_data(text: &str) -> bool {
    any_sentence(text, |sentence| WEATHER_TOLD.is_match(sentence) || PRICE_TOLD.is_match(sentence))
}

// What a song is called says nothing about the sentence.
pattern!(TITLES, "《[^《》]*》");

fn any_sentence(text: &str, holds: impl Fn(&str) -> bool) -> bool {
    let text = TITLES.replace_all(text, "《》");
    let sentences = text.split_inclusive(['。', '！', '？', '!', '?', '\n', '；', '—']).map(str::trim);
    sentences.filter(|sentence| !ASKS.is_match(sentence)).any(holds)
}

/// Whether a question is about weather or prices.
pub fn wants_data(text: &str) -> bool {
    contains_any(text, &WEATHER_WORDS)
        || contains_any(text, &["几度", "多少度", "价格", "行情", "股价", "汇率", "指数", "多少钱", "涨", "跌"])
}

pattern!(
    ASKS_ABOUT,
    r"什么歌|哪一?首|谁唱|谁的|叫什么|歌名|歌词|作者|作词|作曲|表达|意思|是什么|有几首|几首歌|(?:有没有|是不是)在|(?:在|的是?)(?:放|播|唱)?什么"
);

/// Whether somebody wants to know about the music, and not to change it.
pub fn asks_about_music(text: &str) -> bool {
    ASKS_ABOUT.is_match(text) && !contains_any(text, &["换", "切", "下一", "上一", "别的", "其他", "停", "继续"])
}

pattern!(ASKS_ABOUT_BEFORE, r"(?:刚才|刚刚|之前|上次|前面|上一句).*(?:什么|哪|谁|吗|几|怎么)");

/// Whether somebody asks about what was said or done before.
pub fn asks_about_before(text: &str) -> bool {
    ASKS_ABOUT_BEFORE.is_match(text)
}

pattern!(
    ASKS_FOR_WORDS,
    r"(?:讲|说|写|编|念|背|来|作)(?:个|一个|一段|一首|首|段|几句|一下|点)?.{0,12}(?:故事|笑话|童话|诗|小说|剧本|作文|文案|段子|谜语|绕口令|相声)"
);

/// Whether somebody wants to be told something in which people may well say
/// that music plays.
pub fn asks_for_words(text: &str) -> bool {
    ASKS_FOR_WORDS.is_match(text)
}

pattern!(
    SMALL_TALK,
    r"^(?:你好|您好|哈喽|谢谢|多谢|感谢|辛苦了?|晚安|早安|早上好|中午好|下午好|晚上好|再见|拜拜|好的?|嗯+|哦+|行|知道了|明白了?|没事|没什么|不客气|你呢|你|啊|呀|了|吧|小爱同学|小爱)+$"
);

/// Whether somebody asks something.
pub fn is_question(text: &str) -> bool {
    contains_any(text, &["吗", "什么", "怎么", "为何", "几", "多少", "谁", "哪", "？", "?"])
}

/// Whether somebody only is polite.
pub fn is_small_talk(text: &str) -> bool {
    SMALL_TALK.is_match(&NOISE.replace_all(text, ""))
}

pattern!(
    ASKS_FOR_ABILITIES,
    r"(?:会|能|可以|能够)(?:帮我|为我|给我)?(?:做|干|办|播放?|放)?(?:什么|啥|哪些)|有(?:什么|啥|哪些)(?:功能|本事|用)|怎么(?:用|操作|控制)|介绍(?:一下)?(?:你|自己)|你是(?:谁|什么)"
);

/// Whether somebody wants to know what this program can do.
pub fn asks_for_abilities(text: &str) -> bool {
    ASKS_FOR_ABILITIES.is_match(text)
}

pub fn mentions_music(text: &str) -> bool {
    contains_any(text, &["歌", "曲", "音乐", "播", "放", "听", "唱", "台"])
}

/// Whether “再来一首” is about the poem before it and not about music.
pub fn continues_words(text: &str, question: &str) -> bool {
    asks_for_words(question) && !mentions_music(text)
}

/// Whether words like “继续” or “再来一首” after this exchange are about music.
/// `active`: some music plays or is paused.
pub fn continues_music(text: &str, question: &str, answer: &str, active: bool) -> bool {
    let named = mentions_music(text) || text.contains('首');
    !continues_words(text, question) && (active || named || claims_music(answer) || claims_action(answer))
}

/// Whether somebody means a certain song without saying its name.
pub fn means_one(text: &str) -> bool {
    contains_any(text, &["那首", "那个", "《", "叫", "刚才", "之前", "上次"])
}

// ----------------------------------------------------------- short remarks

pattern!(
    AGREES,
    r"^(?:嗯|呃|啊|哦|好的?|好啊|好呀|可以|行|要|是的?|对|没问题|当然|来吧?|就(?:听)?(?:这个|这首|它)|(?:那就)?(?:播放?|放|听)(?:这个|这首|它|一下)?|吧|啊|呀|的|了|，|,)+$"
);

/// Whether an answer offers or recommends something that can be played.
fn offers(answer: &str) -> bool {
    // Books, films and poems have the same marks around their names.
    let other = contains_any(answer, &["书", "小说", "电影", "剧", "作者", "导演", "诗", "看看"]);
    const OFFER: [&str; 14] = [
        "吗",
        "要不要",
        "？",
        "?",
        "推荐",
        "建议",
        "试试",
        "不妨",
        "可以听",
        "适合",
        "想听",
        "想放",
        "告诉我",
        "说一声",
    ];
    contains_any(answer, &OFFER) && !other && !claims_music(answer) && !claims_action(answer)
}

/// Whether short words after this answer may accept some music.
pub fn offers_music(answer: &str) -> bool {
    offers(answer) && (mentions_music(answer) || answer.contains('首'))
}

/// The song the last answer has offered or recommended, if the user agrees to
/// it now.
pub fn accepted_song(answer: &str, text: &str) -> Option<String> {
    let text = NOISE.replace_all(text, "");
    let music = offers_music(answer) || offers(answer) && mentions_music(&text);
    if !music || !AGREES.is_match(&text) {
        return None;
    }
    // “没找到《甲》，但本地有《乙》，要播放吗？”
    let parts = answer.split(['，', ',', '。', '！', '？', '；']);
    parts.filter(|part| !contains_any(part, &["没", "无法", "不能", "抱歉"])).find_map(named_song)
}

pattern!(GOES_ON, r"^(?:那么|那|嗯|还有|然后|再看看|换成)?(?P<other>.{1,12}?)(?:呢|怎么样|如何)$");
pattern!(
    DAY,
    r"今天|今晚|明天|明早|明晚|后天|周末|(?:下个?|这)?(?:周|星期|礼拜)[一二三四五六日天]?|(?:未来|接下来).{1,3}天"
);

/// The whole question behind a short one: “那明天呢” after one about the
/// weather, or “白银呢” after a price.
pub fn whole_question(last: &str, text: &str) -> Option<String> {
    let text = text.trim().trim_matches(EDGE);
    let other = &GOES_ON.captures(text)?["other"];
    if quote_label(last).is_some() && !DAY.is_match(other) {
        return Some(format!("{other}多少钱"));
    }
    weather_ask(last, 0)?;
    if !DAY.is_match(other) {
        return Some(format!("{other}天气怎么样"));
    }
    // The city stays the same.
    let city = weather_city(&DAY.replace_all(last, "")).unwrap_or_default();
    Some(format!("{city}{other}天气怎么样"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claims_are_told_from_offers() {
        for text in [
            "我现在重新为你播放陈九的《雪落下来》。",
            "圣诞夜，推荐一首应景的吧——正在为你播放圣诞歌曲《你最珍贵》，希望你能喜欢。",
            "那就换一首轻松点的，为您播放周杰伦的《听妈妈的话》。",
            "好的，已切换到下一首。",
            "是我上一步没有成功播放，抱歉。我重试《你最珍贵》。",
            "音乐已停止。",
            "音量 20%。",
            "好的，已打开天气页面。",
            "既然你想听点欢快的，那我就给你放五月天的《倔强》吧。",
            "刚才没有成功，我现在重新为你播放。",
            "那就听周杰伦的《晴天》吧。",
            "请欣赏陈奕迅的《十年》。",
            "没问题，《晴天》来了！",
        ] {
            assert!(claims_action(text), "{text}");
        }
        for text in [
            "推荐你听陈九的《雪落下来》，需要我为你播放吗？",
            "抱歉，刚才没能为你播放成功。",
            "从前有座山，山里有个邮差。",
            "你可以喝龙井。",
            "如果想换歌，直接说下一首。",
            "如果你喜欢，我就为你播放《晴天》。",
            "你想听的话，我现在就为你播放《晴天》。",
            "我可以为你播放《晴天》。",
            "那我为你切换到电台，听点电子乐怎么样？",
            "我会帮你播放音乐，也能为你查询天气。",
            "听点音乐：我可以为你播放一些舒缓的旋律，帮你放松一下。",
            "那我给你换个话题吧。",
            "还是我给你放首歌，安静会儿也行。",
            "要不我给你放首轻松的歌吧。",
        ] {
            assert!(!claims_action(text) && !claims_music(text), "{text}");
        }
        assert!(claims_music("正在播放华晨宇的《好想爱这个世界啊》。") && !claims_music("现在没有播放音乐。"));
        for text in [
            "上海明天的天气预报是：阴，气温在 2 到 8 度之间。",
            "明天上海的气温预计在 3 到 10 度之间。",
            "黄金价格 781.25 元，上涨 0.4%。",
        ] {
            assert!(claims_data(text), "{text}");
        }
        assert!(!claims_data("明天是 2026 年 12 月 26 日，星期六。") && !claims_data("水在一百度沸腾。"));
    }

    #[test]
    fn questions_about_music_change_nothing() {
        for text in ["现在放的是什么歌", "这首歌是谁唱的", "刚才那首叫什么", "列表里有几首歌"]
        {
            assert!(asks_about_music(text), "{text}");
        }
        for text in ["这是什么歌，换一首", "放首歌听听", "下一首是什么歌都行"] {
            assert!(!asks_about_music(text), "{text}");
        }
        assert!(asks_for_words("给我讲个很短的故事吧") && asks_for_words("写一首关于音乐的诗"));
        assert!(!asks_for_words("来一首轻松的歌") && !asks_for_words("你说放什么好"));
    }

    #[test]
    fn short_remarks_continue_the_last_question() {
        let whole = |last, text| whole_question(last, text);
        assert_eq!(whole("你好今天的天气怎么样", "那明天呢？").as_deref(), Some("明天天气怎么样"));
        assert_eq!(whole("北京今天天气怎么样", "后天呢").as_deref(), Some("北京后天天气怎么样"));
        assert_eq!(whole("上海明天会下雨吗", "那北京呢").as_deref(), Some("北京天气怎么样"));
        assert_eq!(whole("黄金多少钱", "白银呢？").as_deref(), Some("白银多少钱"));
        for (last, text) in [("讲个故事", "那明天呢"), ("今天天气怎么样", "谢谢"), ("播放晴天", "那夜曲呢")]
        {
            assert_eq!(whole(last, text), None, "{last} {text}");
        }
    }

    #[test]
    fn an_offered_song_is_played_when_the_user_agrees() {
        let offer = "推荐周杰伦的《晴天》，要播放吗？";
        for text in ["好的", "好啊。", "可以，播放吧", "放吧", "嗯，就这首", "行"] {
            assert_eq!(accepted_song(offer, text).as_deref(), Some("周杰伦 晴天"), "{text}");
        }
        assert_eq!(accepted_song("推荐你听陈奕迅的《十年》，要听吗？", "好").as_deref(), Some("陈奕迅 十年"));
        let advice = "为您推荐周杰伦的《最伟大的作品》，旋律大气，非常适合开车。";
        assert_eq!(accepted_song(advice, "好的，放吧").as_deref(), Some("周杰伦 最伟大的作品"));
        assert_eq!(accepted_song("推荐你试试《大海》。", "好的，放吧").as_deref(), Some("大海"));
        let found = "本地歌挺多的，我翻到一首《千千阙歌》（陈慧娴），经典粤语老歌。想放的话跟我说一声就行。";
        assert_eq!(accepted_song(found, "好的，放吧").as_deref(), Some("陈慧娴 千千阙歌"));
        let change = "那我就从本地列表里给你挑一首轻快的，换成周杰伦的《七里香》怎么样？";
        assert_eq!(accepted_song(change, "行").as_deref(), Some("周杰伦 七里香"));
        assert!(offers_music("你可以选个电台听，比如 Groove Salad，想听哪种？") && !offers_music("今天要带伞吗？"));
        let other = "抱歉，我没找到《最炫酷》，但本地还有五月天的《倔强》，要不要播放这首？";
        assert_eq!(accepted_song(other, "好").as_deref(), Some("倔强"));
        for (answer, text) in [
            (offer, "不要"),
            (offer, "换一首"),
            (offer, "好听吗"),
            ("正在播放周杰伦的《晴天》。", "好的"),
            ("推荐刘慈欣的小说《三体》，听说很精彩。", "好的"),
        ] {
            assert_eq!(accepted_song(answer, text), None, "{answer} {text}");
        }
    }

    #[test]
    fn what_goes_on_depends_on_what_was_before() {
        let poem = ("背一首古诗", "床前明月光，疑是地上霜。");
        let song = ("放首歌", "正在播放郭顶的《凄美地》。");
        let talk = ("为什么天是蓝的", "因为空气会散射阳光。");
        for ((question, answer), text, active, music) in [
            (poem, "再来一首", true, false),
            (poem, "继续", false, false),
            (poem, "下一首歌", false, true),
            (song, "继续", false, true),
            (song, "换一首", true, true),
            (talk, "继续", false, false),
            (talk, "继续", true, true),
            (talk, "下一首", false, true),
        ] {
            assert_eq!(continues_music(text, question, answer, active), music, "{question}: {text}, {active}");
        }
        assert!(
            asks_for_abilities("你会什么")
                && asks_for_abilities("你能帮我做什么")
                && asks_for_abilities("怎么用你切歌")
        );
        assert!(!asks_for_abilities("你会放歌吗") && !asks_for_abilities("放什么都可以"));
    }
}
