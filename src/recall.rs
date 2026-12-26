//! Finding something in the memory again: by its words, by how they sound,
//! and by the time it was said.
//!
//! People do not ask with the words they used back then, so no word has to
//! match exactly. Every conversation gets points for the parts it shares with
//! the question, where rare parts count more than common ones.

use std::collections::HashSet;
use std::sync::LazyLock;

use jiff::civil::{Date, Weekday};
use jiff::{ToSpan, ZonedDateTime as Zoned};
use regex::Regex;

use crate::memory::{Context, Turn};
use crate::sound;

/// Share of the question that has to be found.
const ENOUGH: f64 = 0.34;

/// From one moment to another, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub from: i64,
    pub to: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub facts: Vec<String>,
    /// The best ones first.
    pub turns: Vec<Turn>,
}

// ------------------------------------------------------------------ words

/// Parts of a question that say nothing about what is looked for.
static FILLER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:还)?记不记得|(?:你)?(?:还)?记得|有没有|是不是|能不能|帮我|告诉我|查一?下|找一?下|查找|想一?想|",
        r"(?:我|你|我们)?(?:之前|以前|上次|上回|刚才|刚刚|曾经|最近)|(?:跟|和|给)(?:你|我)|(?:说|讲|提|聊|问)(?:过|到|的)?(?:了)?(?:什么|啥)?|",
        r"什么时候|什么|哪里|哪儿|哪个|哪些|哪天|怎么样|怎么|多少|几点|为什么|是谁|谁|啥|",
        r"大前天|前天|昨天|昨晚|今天|今早|明天|上上周|上周|这周|本周|上个月|这个月|本月|去年|今年|早上|上午|中午|下午|晚上|",
        r"请问|请|一下|我们|我|你|您|他|她|它|的|了|吗|呢|吧|啊|呀|嘛|是|在|把|就|也|都|那个|这个|那|这|事情|事|对话|记录|内容",
    ))
    .expect("valid pattern")
});

/// The first of these ask, the second gave no answer. Neither is what
/// somebody looks for, although they share the most words with the question.
static QUESTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[?？]|什么|哪里|哪儿|哪个|多少|怎么|几点|吗|记不记得").expect("valid pattern"));
static IGNORANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"没有(?:找到|相关|查到|记录|听清)|不知道|不清楚|不记得|没能|抱歉").expect("valid pattern")
});

fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

/// Pairs of characters, single characters and whole Latin words with their
/// importance.
fn parts(words: &str) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    let mut add = |part: String, weight: f64| {
        if !out.iter().any(|(known, _)| *known == part) {
            out.push((part, weight));
        }
    };
    let words = words.to_lowercase().replace(['-', '_'], "");
    let mut rest = words.as_str();
    while let Some(first) = rest.chars().next() {
        let same = |c: char| {
            if is_han(first) { is_han(c) } else { first.is_alphanumeric() && c.is_alphanumeric() && !is_han(c) }
        };
        let end = rest.find(|c: char| !same(c)).unwrap_or(rest.len()).max(first.len_utf8());
        let run: Vec<char> = rest[..end].chars().collect();
        if is_han(first) {
            for pair in run.windows(2) {
                add(pair.iter().collect(), 1.0);
            }
            for c in &run {
                add(c.to_string(), if run.len() == 1 { 1.0 } else { 0.3 });
            }
        } else if first.is_alphanumeric() {
            add(run.into_iter().collect(), 1.5);
        }
        rest = &rest[end..];
    }
    out
}

/// A text with everything that is needed to compare it.
struct Text {
    words: String,
    sounds: Vec<String>,
}

impl Text {
    fn new(text: &str) -> Self {
        // Wi-Fi and wifi are the same.
        let words = text.to_lowercase().replace(['-', '_'], "");
        Self { words, sounds: sound::syllables(text) }
    }

    /// 1 for the same characters, less if it only sounds the same.
    fn has(&self, part: &str, spoken: &[String]) -> f64 {
        if self.words.contains(part) {
            1.0
        } else if spoken.len() > 1 && self.sounds.windows(spoken.len()).any(|w| w == spoken) {
            0.7
        } else {
            0.0
        }
    }
}

struct Part {
    text: String,
    spoken: Vec<String>,
    weight: f64,
    /// It appears in at least one of the texts.
    known: bool,
}

struct Question(Vec<Part>);

impl Question {
    /// Weigh the parts by how rare they are in these texts.
    fn new(words: &str, texts: &[&Text]) -> Self {
        let all = texts.len() as f64;
        let weigh = |(text, weight): (String, f64)| {
            let spoken = sound::syllables(&text);
            let count = texts.iter().filter(|t| t.has(&text, &spoken) > 0.0).count();
            // Words nobody ever used cannot tell the texts apart.
            let rare = if count == 0 { 0.5 } else { (1.0 + all / (1.0 + count as f64)).ln() / (1.0 + all).ln() };
            Part { text, spoken, weight: weight * rare, known: count > 0 }
        };
        Self(parts(words).into_iter().map(weigh).collect())
    }

    /// How well a text fits, from 0 to 1: it should have what the others have
    /// of the question, and that should be a good part of the question.
    fn share(&self, text: &Text) -> f64 {
        let sum = |parts: &mut dyn Iterator<Item = f64>| parts.sum::<f64>();
        let found = sum(&mut self.0.iter().map(|p| text.has(&p.text, &p.spoken) * p.weight));
        if found == 0.0 {
            return 0.0;
        }
        let known = sum(&mut self.0.iter().filter(|p| p.known).map(|p| p.weight));
        let all = sum(&mut self.0.iter().map(|p| p.weight));
        found / known * (found / all).sqrt()
    }
}

/// Look for a question within a time. If only the time is wrong, what was
/// found elsewhere is returned with `true`; if only the words are, everything
/// from that time.
pub fn look(memory: &Context, question: &str, span: Option<Span>, limit: usize) -> (Found, bool) {
    let found = search(memory, question, span, limit);
    if span.is_none() || !found.turns.is_empty() {
        return (found, false);
    }
    let elsewhere = search(memory, question, None, limit);
    if !elsewhere.turns.is_empty() {
        return (elsewhere, true);
    }
    (Found { facts: found.facts, ..search(memory, "", span, limit) }, false)
}

/// Look for a question, or for everything within a time if it has no words.
pub fn search(memory: &Context, question: &str, span: Option<Span>, limit: usize) -> Found {
    let words = FILLER.replace_all(question, " ").trim().to_string();
    let inside = |t: &Turn| span.is_none_or(|s| (s.from..s.to).contains(&t.at));
    if parts(&words).is_empty() {
        let latest = memory.turns.iter().rev().filter(|t| span.is_some() && inside(t));
        return Found { facts: Vec::new(), turns: latest.take(limit).cloned().collect() };
    }
    let facts: Vec<Text> = memory.facts.iter().map(|f| Text::new(f)).collect();
    let said: Vec<(Text, Text)> =
        memory.turns.iter().map(|t| (Text::new(&t.transcript), Text::new(&t.reply))).collect();
    // How rare a word is follows from everything, not only from that time.
    let texts: Vec<&Text> = facts.iter().chain(said.iter().flat_map(|(a, b)| [a, b])).collect();
    let question = Question::new(&words, &texts);

    let mut good: Vec<(f64, &String)> = memory.facts.iter().zip(&facts).map(|(f, t)| (question.share(t), f)).collect();
    good.retain(|(share, _)| *share >= ENOUGH);
    good.sort_by(|a, b| b.0.total_cmp(&a.0));
    let newest = memory.turns.last().map_or(0, |t| t.at);
    let mut best: Vec<(f64, &Turn)> = Vec::new();
    for (turn, (user, reply)) in memory.turns.iter().zip(&said).filter(|(t, _)| inside(t)) {
        let share = question.share(user).max(question.share(reply) * 0.8);
        if share < ENOUGH {
            continue;
        }
        let empty = if IGNORANCE.is_match(&turn.reply) { 0.4 } else { 1.0 };
        let asks = if QUESTION.is_match(&turn.transcript) { 0.8 } else { 1.0 };
        let days = (newest - turn.at).max(0) as f64 / 86_400.0;
        best.push((share * empty * asks + 0.08 * (-days / 30.0).exp(), turn));
    }
    best.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.at.cmp(&a.1.at)));
    // The same question asked several times has one answer.
    let mut seen = HashSet::new();
    let turns = best.into_iter().map(|(_, turn)| turn).filter(|t| seen.insert((&t.transcript, &t.reply)));
    Found {
        facts: good.into_iter().take(limit).map(|(_, f)| f.clone()).collect(),
        turns: turns.take(limit).cloned().collect(),
    }
}

// ------------------------------------------------------------------- time

const COUNT: &str = r"(\d{1,3}|[一二两三四五六七八九十]{1,3})";

static AGO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("{COUNT}(天|个?星期|周|个月)(?:以?前|之前)")).expect("valid"));
static LATELY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("(?:最近|近|过去|这){COUNT}(天|个?星期|周|个月)")).expect("valid"));
static WEEKDAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(上上|上|这|本)?个?(?:周|星期|礼拜)([一二三四五六日天])").expect("valid"));
static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("(?:{COUNT}月份?)?{COUNT}(?:日|号)")).expect("valid"));
static MONTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("{COUNT}月份")).expect("valid"));

fn count(text: &str) -> Option<i64> {
    if let Ok(n) = text.parse() {
        return Some(n);
    }
    let digit =
        |c: char| "一二三四五六七八九".chars().position(|d| d == c).map(|i| i as i64 + 1).or((c == '两').then_some(2));
    match text.split_once('十') {
        Some((tens, ones)) => {
            let tens = if tens.is_empty() { 1 } else { digit(tens.chars().next()?)? };
            let ones = if ones.is_empty() { 0 } else { digit(ones.chars().next()?)? };
            Some(tens * 10 + ones)
        }
        None => digit(text.chars().next()?).filter(|_| text.chars().count() == 1),
    }
}

/// The time a sentence speaks about, always in the past.
pub fn span(text: &str, now: &Zoned) -> Option<Span> {
    let calendar = Calendar { text, now, today: now.date() };
    let (today, back) = (calendar.today, |days| calendar.back(days));
    let width = |unit: &str| match unit {
        "天" => 1,
        _ if unit.ends_with('月') => 30,
        _ => 7,
    };
    if let Some(found) = AGO.captures(text) {
        let ago = count(&found[1])? * width(&found[2]);
        // “两周前” is not meant to the day.
        let around = if &found[2] == "天" { 0 } else { width(&found[2]) / 2 };
        return if around == 0 { calendar.day(back(ago)) } else { calendar.days(back(ago + around), 2 * around + 1) };
    }
    if let Some(found) = LATELY.captures(text) {
        let length = count(&found[1])? * width(&found[2]);
        return calendar.days(back(length - 1), length);
    }
    if let Some(found) = WEEKDAY.captures(text) {
        return calendar.weekday(found.get(1).map(|m| m.as_str()), &found[2]);
    }
    if let Some(found) = DATE.captures(text) {
        let number = |i: usize| found.get(i).and_then(|m| count(m.as_str()));
        let month = number(1).map_or(today.month(), |m| m as i8);
        let mut date = Date::new(today.year(), month, number(2)? as i8).ok()?;
        if date > today {
            let earlier = if found.get(1).is_some() { 12.months() } else { 1.month() };
            date = date.saturating_sub(earlier);
        }
        return calendar.day(date);
    }
    if let Some(found) = MONTH.captures(text) {
        let first = Date::new(today.year(), count(&found[1])? as i8, 1).ok()?;
        return calendar.month(if first > today { first.saturating_sub(1.year()) } else { first });
    }
    calendar.named()
}

/// Turns the words for a time into one, seen from now.
struct Calendar<'a> {
    text: &'a str,
    now: &'a Zoned,
    today: Date,
}

impl Calendar<'_> {
    fn has(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.text.contains(w))
    }

    fn back(&self, days: i64) -> Date {
        self.today.saturating_sub(days.days())
    }

    fn monday(&self) -> Date {
        self.back(self.today.weekday().to_monday_zero_offset() as i64)
    }

    /// So many days from the first one on.
    fn days(&self, first: Date, count: i64) -> Option<Span> {
        let zone = || self.now.time_zone().clone();
        let at = |date: Date| date.to_zoned_datetime(zone()).ok().map(|t| t.timestamp().as_second());
        Some(Span { from: at(first)?, to: at(first.saturating_add(count.days()))? })
    }

    /// One day, or the part of it that is meant.
    fn day(&self, date: Date) -> Option<Span> {
        let whole = self.days(date, 1)?;
        let (from, to) = match () {
            _ if self.has(&["晚上", "昨晚", "今晚", "夜里"]) => (17, 29),
            _ if self.has(&["早上", "今早", "上午", "早晨"]) => (4, 12),
            _ if self.has(&["中午"]) => (11, 14),
            _ if self.has(&["下午", "傍晚"]) => (12, 19),
            _ => return Some(whole),
        };
        Some(Span { from: whole.from + from * 3600, to: whole.from + to * 3600 })
    }

    fn month(&self, date: Date) -> Option<Span> {
        let first = date.first_of_month();
        self.days(first, first.days_in_month() as i64)
    }

    /// “周三” or “上周三”.
    fn weekday(&self, week: Option<&str>, name: &str) -> Option<Span> {
        let offset = "一二三四五六日".chars().position(|c| name.starts_with(c)).unwrap_or(6) as i64;
        let weeks = match week {
            Some("上上") => 2,
            Some("上") => 1,
            Some(_) => 0,
            // Without a word the last such day is meant.
            None => i64::from(offset > self.today.weekday().to_monday_zero_offset() as i64),
        };
        self.day(self.monday().saturating_add((offset - weeks * 7).days()))
    }

    /// Words without a number.
    fn named(&self) -> Option<Span> {
        let (today, monday) = (self.today, self.monday());
        match () {
            _ if self.has(&["大前天"]) => self.day(self.back(3)),
            _ if self.has(&["前天"]) => self.day(self.back(2)),
            _ if self.has(&["昨天", "昨晚"]) => self.day(self.back(1)),
            _ if self.has(&["今天", "今早", "今晚"]) => self.day(today),
            _ if self.has(&["这几天", "前几天"]) => self.days(self.back(6), 7),
            _ if self.has(&["上上周", "上上个星期"]) => self.days(monday.saturating_sub(14.days()), 7),
            _ if self.has(&["上周", "上个星期", "上星期", "上礼拜"]) => {
                self.days(monday.saturating_sub(7.days()), 7)
            }
            _ if self.has(&["这周", "本周", "这个星期", "这星期"]) => self.days(monday, 7),
            _ if self.has(&["上个月"]) => self.month(today.first_of_month().saturating_sub(1.day())),
            _ if self.has(&["这个月", "本月"]) => self.month(today),
            _ if self.has(&["去年"]) => self.days(Date::new(today.year() - 1, 1, 1).ok()?, 366),
            _ => None,
        }
    }
}

/// `昨天 18:20`, or with the date if it is longer ago.
pub fn moment(at: i64, now: &Zoned) -> String {
    let Ok(time) = jiff::Timestamp::from_second(at) else { return String::new() };
    if at <= 0 {
        return String::new();
    }
    let time = time.to_zoned_datetime(now.time_zone().clone());
    let days = time.date().until(now.date()).map_or(99, |s| s.get_days());
    let week = ["一", "二", "三", "四", "五", "六", "日"][time.weekday().since(Weekday::Monday) as usize % 7];
    let clock = time.strftime("%H:%M");
    match days {
        0 => format!("今天 {clock}"),
        1 => format!("昨天 {clock}"),
        2 => format!("前天 {clock}"),
        _ if time.year() == now.year() => format!("{} 月 {} 日 周{week} {clock}", time.month(), time.day()),
        _ => format!("{} 年 {} 月 {} 日 {clock}", time.year(), time.month(), time.day()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Zoned {
        "2026-12-24T20:00:00+08:00[Asia/Shanghai]".parse().unwrap()
    }

    fn at(text: &str) -> i64 {
        format!("{text}:00+08:00[Asia/Shanghai]").parse::<Zoned>().unwrap().timestamp().as_second()
    }

    fn memory() -> Context {
        let turn = |time: &str, user: &str, reply: &str| Turn {
            transcript: user.into(),
            reply: reply.into(),
            at: at(time),
            done: false,
        };
        Context {
            facts: vec!["我喜欢喝龙井茶".into(), "家里的 Wi-Fi 叫 Sunrise".into(), "女儿的生日是三月五号".into()],
            turns: vec![
                turn("2026-12-10T09:00", "推荐一道简单的晚餐", "番茄鸡蛋面，简单又暖胃。"),
                turn("2026-12-16T18:30", "我把车停在了地下二层 C 区", "好的，祝你购物愉快。"),
                turn("2026-12-18T10:00", "明天上海会下雨吗", "会下雨。上海明天小雨。"),
                turn("2026-12-20T21:00", "快递放在物业那里了", "记得带上取件码去拿。"),
                turn("2026-12-23T08:10", "我上次说车停在哪里", "抱歉，我没有找到相关的记录。"),
                turn("2026-12-23T19:00", "放一首晴天", "正在播放周杰伦的《晴天》。"),
            ],
        }
    }

    fn first(question: &str) -> String {
        search(&memory(), question, None, 5).turns.first().map_or(String::new(), |t| t.transcript.clone())
    }

    #[test]
    fn other_words_find_the_same_thing() {
        // The question that was not answered shares more words, but is no answer.
        for question in ["我上次说车停在哪里", "停车位置", "车停哪了", "我的车在哪儿", "停车"]
        {
            assert_eq!(first(question), "我把车停在了地下二层 C 区", "{question}");
        }
        assert_eq!(first("快递在哪"), "快递放在物业那里了");
        assert_eq!(first("取件码"), "快递放在物业那里了", "answers count as well");
        assert_eq!(first("快弟"), "快递放在物业那里了", "a recogniser writes what it hears");
        assert_eq!(first("护照"), "");
        let facts = |question: &str| search(&memory(), question, None, 5).facts;
        assert_eq!(facts("我爱喝什么茶"), ["我喜欢喝龙井茶"]);
        assert_eq!(facts("女儿生日是哪天"), ["女儿的生日是三月五号"]);
        assert_eq!(facts("wifi 叫什么名字"), ["家里的 Wi-Fi 叫 Sunrise"]);
    }

    #[test]
    fn a_time_is_enough() {
        let day = |text: &str| {
            let found = look(&memory(), text, span(text, &now()), 5).0.turns;
            found.into_iter().map(|t| t.transcript).collect::<Vec<_>>()
        };
        assert_eq!(day("昨天我说了什么"), ["放一首晴天", "我上次说车停在哪里"]);
        assert_eq!(day("昨天晚上我让你放什么歌")[0], "放一首晴天");
        assert_eq!(day("上周我说车停在哪里"), ["我把车停在了地下二层 C 区"]);
        assert_eq!(day("12月20号的快递"), ["快递放在物业那里了"]);
        assert!(day("前天说了什么").is_empty());
        assert!(search(&memory(), "", None, 5).turns.is_empty());
        let (found, elsewhere) = look(&memory(), "快递放在哪里", span("昨天", &now()), 5);
        assert!(elsewhere && found.turns[0].transcript == "快递放在物业那里了", "it was another day");
    }

    #[test]
    fn times_in_words() {
        let day = |text: &str| {
            let s = span(text, &now()).unwrap_or_else(|| panic!("{text}"));
            let show = |t: i64| {
                jiff::Timestamp::from_second(t)
                    .unwrap()
                    .to_zoned_datetime(now().time_zone().clone())
                    .strftime("%m-%d %H")
                    .to_string()
            };
            (show(s.from), show(s.to))
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(day("昨天"), pair("12-23 00", "12-24 00"));
        assert_eq!(day("昨晚说的歌"), pair("12-23 17", "12-24 05"));
        assert_eq!(day("今天上午"), pair("12-24 04", "12-24 12"));
        assert_eq!(day("三天前"), pair("12-21 00", "12-22 00"));
        assert_eq!(day("最近十天"), pair("12-15 00", "12-25 00"));
        assert_eq!(day("上周"), pair("12-14 00", "12-21 00"));
        assert_eq!(day("上周三"), pair("12-16 00", "12-17 00"));
        assert_eq!(day("周二"), pair("12-22 00", "12-23 00"));
        assert_eq!(day("星期日"), pair("12-20 00", "12-21 00"));
        assert_eq!(day("十二月五号"), pair("12-05 00", "12-06 00"));
        assert_eq!(day("28号"), pair("11-28 00", "11-29 00"));
        assert_eq!(day("上个月"), pair("11-01 00", "12-01 00"));
        assert_eq!(day("十月份"), pair("10-01 00", "11-01 00"));
        for text in ["我的车停在哪里", "一号店", "下周"] {
            assert!(span(text, &now()).is_none() || text == "一号店", "{text}");
        }
    }

    #[test]
    fn a_long_memory_is_searched_quickly() {
        let mut long = memory();
        let talk = ["明天天气怎么样", "放一首周杰伦的歌", "现在几点了", "茅台股价多少", "给我讲个关于海边的故事"];
        for i in 0..crate::memory::MAX_TURNS as i64 {
            let text = talk[i as usize % talk.len()];
            let reply = format!("这是第 {i} 次的回答，内容比问题要长一些，大概有四十个字左右，这样才像真的对话。");
            long.turns.push(Turn { transcript: text.into(), reply, at: at("2026-12-23T20:00") + i, done: false });
        }
        let started = std::time::Instant::now();
        assert_eq!(search(&long, "车停在哪里", None, 5).turns[0].transcript, "我把车停在了地下二层 C 区");
        assert_eq!(search(&long, "快递", None, 5).turns[0].transcript, "快递放在物业那里了");
        assert!(started.elapsed().as_millis() < 1500, "{:?}", started.elapsed());
        println!("{:?}", started.elapsed() / 2);
    }

    #[test]
    fn moments_for_people() {
        assert_eq!(moment(at("2026-12-24T18:20"), &now()), "今天 18:20");
        assert_eq!(moment(at("2026-12-23T08:05"), &now()), "昨天 08:05");
        assert_eq!(moment(at("2026-12-16T18:30"), &now()), "12 月 16 日 周三 18:30");
        assert_eq!(moment(at("2025-12-16T18:30"), &now()), "2025 年 12 月 16 日 18:30");
        assert_eq!(moment(0, &now()), "");
    }
}
