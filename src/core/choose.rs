//! Choosing music that nobody named: any at all, another song, or one of a
//! kind. A model may turn a sentence into steps for the player and pick from
//! the songs there are, but the program takes the steps. So a wish for music
//! always ends in music and never only in words.

use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use log::{debug, info};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Core;
use super::agent::Request;
use super::music::{Found, music_state};
use super::shelves::Shelf;
use super::tools::Outcome;
use crate::config::Config;
use crate::intents::{self, Loudness, MusicAction, Wish};
use crate::music::library::LocalTrack;
use crate::music::online::Provider;
use crate::music::web::Account;
use crate::prompts;
use crate::util::{Fail, Res, clip};

/// Songs a model looks over at once.
const SHOWN: usize = 160;
/// Songs that make it worth to pick one of them; from fewer one would hear the
/// same ones again and again.
const ENOUGH: usize = 5;
/// Songs that are tried before the next source gets its turn.
const TRIES: usize = 3;
/// Pages of music services are slow, and somebody waits.
const PATIENCE: Duration = Duration::from_secs(14);
/// Steps a sentence may have.
const STEPS: usize = 4;

/// One step for the player, as a model writes it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct Step {
    #[serde(rename = "do")]
    action: String,
    song: String,
    artist: String,
    kind: String,
    from: String,
    to: Value,
}

static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{[^{}]*\}").expect("valid pattern"));

/// The steps in an answer, or `None` if it is something else. Some models
/// write a list, others one step in every line.
fn read_steps(answer: &str) -> Option<Vec<Step>> {
    let steps: Vec<Step> =
        STEP.find_iter(answer).map(|step| serde_json::from_str(step.as_str())).collect::<Result<_, _>>().ok()?;
    let none = steps.is_empty() && !answer.contains("[]");
    (!none && steps.len() <= STEPS).then(|| without_detours(steps))
}

/// “换一首，要欢快的” may become `next` and then `play`. Nobody wants to hear
/// the song in between. Several to play are a choice, the best one first.
fn without_detours(steps: Vec<Step>) -> Vec<Step> {
    let chooses = |step: &Step| matches!(step.action.as_str(), "play" | "next" | "previous" | "stop" | "resume");
    let plays = steps.iter().any(|step| step.action == "play");
    let last = steps.iter().rposition(chooses);
    let kept = steps.into_iter().enumerate().filter(|(i, step)| match step.action.as_str() {
        "play" => true,
        _ => !chooses(step) || !plays && Some(*i) == last,
    });
    kept.map(|(_, step)| step).collect()
}

/// The numbers in an answer, in their order and each only once.
fn read_numbers(answer: &str, count: usize) -> Vec<usize> {
    let mut numbers = Vec::new();
    for number in answer.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse::<usize>().ok()) {
        if (1..=count).contains(&number) && !numbers.contains(&(number - 1)) {
            numbers.push(number - 1);
        }
    }
    numbers
}

pub(super) fn shuffle<T>(list: &mut [T]) {
    for last in (1..list.len()).rev() {
        list.swap(last, rand::random_range(0..=last));
    }
}

impl Core {
    // -------------------------------------------------------- any, another

    /// Play something from the first source that has enough to choose from.
    /// Songs that can be heard as a whole come first, wherever they are.
    pub(super) async fn surprise(&self, source: &str, view: &str) -> Res<String> {
        let chosen = self.state.lock().source;
        let (mut problem, mut trial, mut few) = (None, None, Vec::new());
        for name in self.sources(source)? {
            let Some(provider) = Provider::parse(&name) else {
                self.player.rescan(Duration::from_secs(60)).await;
                match self.player.play_random().await {
                    Some(Ok(reply)) => {
                        self.started(Shelf::Local, view);
                        return Ok(reply);
                    }
                    Some(Err(e)) => problem = Some(e),
                    None => {}
                }
                continue;
            };
            // Without an account these mostly answer that one is needed.
            let known = !provider.is_web() || self.player.web.account(provider) == Account::SignedIn;
            if source == "auto" && chosen != Some(provider.key()) && !known {
                continue;
            }
            match self.offered(provider).await {
                Ok(list) => {
                    let whole = self.whole_songs(&list);
                    if whole.len() >= ENOUGH || provider == Provider::Radio && !list.is_empty() {
                        match self.try_songs(provider, &list, whole, view).await {
                            Ok((reply, false)) => return Ok(reply),
                            Ok((reply, true)) => trial = Some(reply),
                            Err(e) => problem = Some(e),
                        }
                    } else {
                        few.push((provider, list, whole));
                    }
                }
                Err(e) => problem = Some(e),
            }
        }
        for (provider, list, whole) in few {
            let any = if whole.is_empty() { (0..list.len()).collect() } else { whole };
            match self.try_songs(provider, &list, any, view).await {
                Ok((reply, _)) => return Ok(reply),
                Err(e) => problem = Some(e),
            }
        }
        match (trial, problem) {
            (Some(reply), _) => Ok(reply),
            (None, Some(e)) => Err(e),
            (None, None) => Ok("还没有可以播放的音乐。请在控制页的“音乐”中选择文件夹，或添加其他音源。".into()),
        }
    }

    /// Places of the songs that can be heard as a whole, as far as it is known.
    fn whole_songs(&self, list: &[Found]) -> Vec<usize> {
        let whole = |song: &Found| match song {
            Found::Online(track) => self.player.web.plays_whole(track),
            Found::Local(_) => true,
        };
        (0..list.len()).filter(|i| whole(&list[*i])).collect()
    }

    /// Start one of these songs, if possible one that is more than a trial.
    /// Tells also whether it is only that.
    async fn try_songs(
        &self, provider: Provider, list: &[Found], mut places: Vec<usize>, view: &str,
    ) -> Res<(String, bool)> {
        // The user's own station is the first of the list.
        if provider != Provider::Radio {
            shuffle(&mut places);
        }
        let begin = Instant::now();
        let (mut trial, mut problem) = (None, None);
        for index in places.into_iter().take(TRIES) {
            if begin.elapsed() > PATIENCE {
                break;
            }
            match self.play_found(list, index, view).await {
                Ok(reply) => {
                    self.started(Shelf::Online(provider), view);
                    if !self.player.snapshot().trial {
                        return Ok((reply, false));
                    }
                    trial = Some(reply);
                }
                Err(e) => {
                    let login = e.to_string().contains("需要登录");
                    problem = Some(e);
                    if login {
                        break;
                    }
                }
            }
        }
        match (trial, problem) {
            (Some(reply), _) => Ok((reply, true)),
            (None, Some(e)) => Err(e),
            (None, None) => Err(Fail::Platform(format!("{}没有可以播放的歌曲。", provider.label()))),
        }
    }

    /// The next song of the list for a key, and after the last one any other.
    pub(super) async fn next_by_key(&self, view: &str) -> Res<String> {
        if self.player.is_idle() || self.player.has_following() {
            return self.player.command(MusicAction::Next, "").await;
        }
        self.surprise("auto", view).await
    }

    /// Another song than the present one. The list goes on as long as it has
    /// more than trials; then it may be any other.
    pub(super) async fn another_song(&self, view: &str) -> Res<String> {
        let begin = Instant::now();
        let before = self.player.snapshot().track_id;
        for _ in 0..TRIES {
            if !self.player.has_next() || begin.elapsed() > PATIENCE {
                break;
            }
            let reply = self.player.command(MusicAction::Next, "").await?;
            let now = self.player.snapshot();
            if now.track_id.is_some() && now.track_id != before && !now.trial {
                return Ok(reply);
            }
        }
        self.surprise("auto", view).await
    }

    // ------------------------------------------------------------- by kind

    /// What somebody wishes for without a name.
    pub(super) async fn grant(&self, config: &Config, wish: &Wish) -> Res<String> {
        let view = self.state.lock().here();
        let source = if wish.source.is_empty() { "auto" } else { wish.source };
        if !wish.kind.is_empty() {
            return self.play_kind(config, &wish.kind, source).await;
        }
        // “播放音乐” goes on with what there was, “随便放一首” does not.
        if wish.another || source != "auto" {
            return self.surprise(source, &view).await;
        }
        self.play_anything(source, &view).await
    }

    /// Play songs of a kind, for example “中文” or “适合开车”. The user's own
    /// ones come first, because they are complete and start at once.
    pub(super) async fn play_kind(&self, config: &Config, kind: &str, source: &str) -> Res<String> {
        let view = self.state.lock().here();
        if matches!(source, "auto" | "local") {
            let songs = self.local_of_kind(config, kind).await;
            if !songs.is_empty() {
                let shown = songs.iter().cloned().map(Found::Local).collect();
                let reply = self.player.play_local(songs, 0).await?;
                self.state.lock().found = Arc::new(shown);
                self.started(Shelf::Found, &view);
                return Ok(reply);
            }
        }
        if source != "local"
            && let Some(reply) = self.online_of_kind(config, kind, source, &view).await
        {
            return Ok(reply);
        }
        let other = self.surprise(source, &view).await?;
        Ok(format!("没有找到“{kind}”的歌曲，先播放别的。{other}"))
    }

    /// Songs of the library that fit, the best ones first. The language shows
    /// in the names, everything else is up to a model.
    async fn local_of_kind(&self, config: &Config, kind: &str) -> Vec<LocalTrack> {
        self.player.rescan(Duration::from_secs(60)).await;
        let present = self.player.snapshot().track_id;
        let (tongue, rest) = intents::tongue(kind);
        let fits = |t: &&LocalTrack| {
            Some(&t.id) != present.as_ref() && tongue.is_none_or(|tongue| tongue.fits(&t.title, &t.artist))
        };
        let mut songs: Vec<LocalTrack> = self.player.library.tracks().iter().filter(fits).cloned().collect();
        shuffle(&mut songs);
        if rest.is_empty() || songs.is_empty() {
            return songs;
        }
        songs.truncate(SHOWN);
        let row = |(i, t): (usize, &LocalTrack)| format!("{}. {} {}", i + 1, t.artist, t.title);
        let list: Vec<String> = songs.iter().enumerate().map(row).collect();
        let question = format!("歌单：\n{}\n\n要求：{kind}", prompts::safe(&list.join("\n")));
        let answer = self.quick_answer(config, prompts::CHOOSE_SONGS, &question).await.unwrap_or_default();
        read_numbers(&answer, songs.len()).into_iter().map(|i| songs[i].clone()).collect()
    }

    /// The same from a service: its hits in a language, or well-known songs
    /// that a model names.
    async fn online_of_kind(&self, config: &Config, kind: &str, source: &str, view: &str) -> Option<String> {
        let begin = Instant::now();
        let usable = |name: &String| {
            let provider = Provider::parse(name).filter(|p| *p != Provider::Radio)?;
            let known = !provider.is_web() || self.player.web.account(provider) == Account::SignedIn;
            (known || source != "auto").then_some(provider)
        };
        let providers: Vec<Provider> = self.sources(source).ok()?.iter().filter_map(usable).collect();
        if providers.is_empty() {
            return None;
        }
        let (tongue, rest) = intents::tongue(kind);
        let mut trial = None;
        if let Some(tongue) = tongue.filter(|_| rest.is_empty()) {
            for provider in &providers {
                let Ok(list) = self.offered(*provider).await else { continue };
                let fits = |i: &usize| {
                    let (title, artist) = list[*i].names();
                    tongue.fits(title, artist)
                };
                let places: Vec<usize> = self.whole_songs(&list).into_iter().filter(fits).collect();
                match self.try_songs(*provider, &list, places, view).await {
                    Ok((reply, false)) => return Some(reply),
                    Ok((reply, true)) => trial = Some(reply),
                    Err(_) => {}
                }
            }
        }
        let names = self.quick_answer(config, prompts::NAME_SONGS, kind).await.unwrap_or_default();
        for name in names.lines().map(|line| line.trim_start_matches(|c: char| !c.is_alphanumeric())) {
            if begin.elapsed() > PATIENCE {
                break;
            }
            let name = name.replace(['-', '《', '》'], " ");
            if name.trim().is_empty() || name.chars().count() > 60 {
                continue;
            }
            for provider in &providers {
                match self.search_source(name.trim(), provider.key(), true, view).await {
                    Ok(Some(reply)) if !self.player.snapshot().trial => return Some(reply),
                    Ok(Some(reply)) => trial = Some(reply),
                    _ => {}
                }
            }
        }
        trial
    }

    // ----------------------------------------------------------- sentences

    /// Let a model turn a sentence into steps for the player, and take them.
    /// `None` if it is about something else.
    pub(super) async fn steer_music(&self, r: &Request) -> Option<String> {
        let begin = Instant::now();
        let mut lines = vec![format!("（{}）", music_state(&self.player.snapshot()))];
        let talk = self.recent_talk();
        if !talk.is_empty() {
            lines.push("前面的对话：".into());
            let exchange = |(said, answer): &(String, String)| {
                format!("用户：{said}\n回答：{}", clip(answer, 160).replace('\n', " "))
            };
            lines.extend(talk.iter().map(exchange));
        }
        lines.push(format!("用户现在说：{}", r.text));
        let answer = self.quick_answer(&r.config, prompts::MUSIC_STEPS, &prompts::safe(&lines.join("\n"))).await?;
        let steps = read_steps(&answer).filter(|steps| !steps.is_empty())?;
        info!("对话模型用 {:.2} 秒把这句话变成 {} 步播放操作", begin.elapsed().as_secs_f64(), steps.len());
        let (mut replies, mut missing, mut played) = (Vec::new(), None, false);
        for step in &steps {
            let plays = step.action == "play";
            if plays && played {
                continue;
            }
            let Some(result) = self.take_step(&r.config, step).await else { continue };
            match result {
                Ok(Outcome::Done(text)) => {
                    played |= plays;
                    replies.push(text);
                }
                Ok(Outcome::Nothing(text)) => missing = missing.or(Some(text)),
                Err(e) => replies.push(e.to_string()),
            }
        }
        replies.extend(missing.filter(|_| !played));
        (!replies.is_empty()).then(|| replies.join(""))
    }

    /// `None` for a step that does not exist.
    async fn take_step(&self, config: &Config, step: &Step) -> Option<Res<Outcome>> {
        let word = |text: &str| clip(text.trim(), 60).to_string();
        let source = if Shelf::of(step.from.trim()).is_some() { step.from.trim() } else { "auto" };
        if step.action == "volume" {
            let change = match (step.to.as_str(), step.to.as_u64()) {
                (Some("up"), _) => Loudness::Up,
                (Some("down"), _) => Loudness::Down,
                (Some(text), _) => Loudness::To(text.trim_end_matches('%').parse().ok().filter(|v| *v <= 100)?),
                (None, Some(percent @ 0..=100)) => Loudness::To(percent as u8),
                _ => return None,
            };
            return Some(self.set_loudness(change).await.map(Outcome::Done));
        }
        let action = MusicAction::parse(&step.action)?;
        // Some models write the singer into both fields.
        let song = if step.song.trim() == step.artist.trim() { "" } else { step.song.as_str() };
        let name = word(&format!("{} {song}", step.artist));
        if action == MusicAction::Play && name.is_empty() {
            let own = if source == "auto" { "" } else { Shelf::of(source)?.key() };
            // Whoever talks about music that plays wants another one.
            let another = !self.player.is_idle() && !self.player.snapshot().paused;
            let wish = Wish { source: own, kind: word(&step.kind), another };
            return Some(self.grant(config, &wish).await.map(Outcome::Done));
        }
        let name = if action == MusicAction::Play { name } else { String::new() };
        Some(self.control_music(action, &name, source).await)
    }

    /// Ask the conversation model something that is not part of the talk.
    async fn quick_answer(&self, config: &Config, task: &str, question: &str) -> Option<String> {
        let messages = [json!({"role": "system", "content": task}), json!({"role": "user", "content": question})];
        let message = self.ai.chat(config, &messages, &[]).await.ok()?;
        debug!("对话模型的回答：{}", clip(message.text(), 300).replace('\n', " "));
        Some(message.text().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_read_from_what_models_write() {
        let step = |action: &str| Step { action: action.into(), ..Default::default() };
        assert_eq!(read_steps("[]"), Some(vec![]));
        assert_eq!(read_steps(r#"[{"do":"next"}]"#), Some(vec![step("next")]));
        assert_eq!(read_steps("```json\n[{\"do\": \"next\"}]\n```"), Some(vec![step("next")]));
        assert_eq!(read_steps(r#"{"do":"pause"}"#), Some(vec![step("pause")]));
        let lines = read_steps("{\"do\":\"volume\",\"to\":\"down\"}\n{\"do\":\"next\"}").unwrap();
        assert_eq!(lines.iter().map(|s| s.action.as_str()).collect::<Vec<_>>(), ["volume", "next"]);
        let play = read_steps(r#"[{"do":"volume","to":30},{"do":"play","kind":"中文","from":"local"}]"#).unwrap();
        assert_eq!((play[0].to.as_u64(), play[1].kind.as_str(), play[1].from.as_str()), (Some(30), "中文", "local"));
        let detour = read_steps(r#"[{"do":"volume","to":"up"},{"do":"next"},{"do":"play","kind":"欢快"}]"#).unwrap();
        assert_eq!(detour.iter().map(|s| s.action.as_str()).collect::<Vec<_>>(), ["volume", "play"]);
        let choice = read_steps(r#"[{"do":"play","song":"十年"},{"do":"play","song":"晴天"}]"#).unwrap();
        assert_eq!(choice.iter().map(|s| s.song.as_str()).collect::<Vec<_>>(), ["十年", "晴天"]);
        for bad in ["好的，正在播放。", "", "[1, 2]", r#"[{"do":next}]"#, "[{},{},{},{},{}]"] {
            assert_eq!(read_steps(bad), None, "{bad}");
        }
    }

    #[test]
    fn numbers_are_read_from_what_models_write() {
        assert_eq!(read_numbers("3, 1，12、3", 12), [2, 0, 11]);
        assert_eq!(read_numbers("0", 12), Vec::<usize>::new());
        assert_eq!(read_numbers("第 2 首和第 99 首", 12), [1]);
    }
}
