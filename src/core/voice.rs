//! A spoken conversation, from the first sound to the end of the answer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use log::{info, warn};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use super::agent::{Answer, Request};
use super::{Core, Overlay, State};
use crate::ai::speech::Speaking;
use crate::ai::stream::{join, sentences};
use crate::ai::{Choice, Loudness, Recording, raise, wav};
use crate::config::{Config, Role};
use crate::intents::transcript_key;
use crate::memory::{self, Context};
use crate::queries::Query;
use crate::remote::atvv::Event;
use crate::util::{Fail, Res, chars, input, service};

const LISTENING: &str = "正在听…";
/// Characters of an answer that fit on the panel.
const PAGE: usize = 100;

/// What the user said, typed on the control page, or chose with a key.
enum Question {
    Sound(Recording),
    Text(String),
    /// One of the user's own addresses.
    Endpoint(Box<Query>),
    /// Say the last answer once more.
    Again,
}

#[derive(Default)]
pub struct Voice {
    /// Counts recordings; results of an earlier one are ignored.
    generation: u64,
    listening: bool,
    answering: bool,
    /// Settings at the start of the recording. A change while speaking must
    /// not send the sound to a service the user had not chosen then.
    config: Option<Arc<Config>>,
    caption: Option<AbortHandle>,
    answer: Option<AbortHandle>,
    /// The remote that is recording; others have to wait.
    remote: String,
    /// The last question and its answer.
    last: Option<(String, String)>,
}

/// An answer that needs no understanding.
enum Ready {
    Ask(Box<Query>),
    Say(String),
}

impl Voice {
    fn stop_caption(&mut self) {
        if let Some(task) = self.caption.take() {
            task.abort();
        }
    }
}

impl State {
    /// The conversation is over, and the page below it is seen again.
    fn close_overlay(&mut self) {
        self.overlay = None;
        // Somebody is still there.
        let now = Instant::now();
        self.views.values_mut().filter(|v| !v.is_fixed()).for_each(|v| v.used = now);
    }
}

impl Core {
    pub(super) fn on_voice(&self, address: &str, event: Event) {
        {
            let mut s = self.state.lock();
            if event == Event::Started {
                s.voice.remote = address.to_string();
            } else if s.voice.remote != address {
                return;
            }
        }
        match event {
            Event::Started => self.listen(),
            Event::Partial(pcm) => self.caption(pcm),
            Event::Complete(pcm) => self.answer_recording(pcm),
            Event::Aborted => self.stop_listening(),
            Event::Ready | Event::Command(_) => {}
        }
    }

    fn overlay(&self, title: &'static str, user: impl Into<String>, reply: impl Into<String>) {
        self.state.lock().overlay = Some(Overlay { title, user: user.into(), reply: reply.into() });
        self.touch();
    }

    /// Change the answer part of a running conversation.
    pub(super) fn set_reply(&self, reply: &str) {
        let changed = match &mut self.state.lock().overlay {
            Some(o) if o.reply != reply => {
                o.reply = reply.to_string();
                true
            }
            _ => false,
        };
        if changed {
            self.touch();
        }
    }

    /// The voice key went down. It also interrupts a running answer.
    fn listen(&self) {
        {
            let s = &mut *self.state.lock();
            let v = &mut s.voice;
            v.generation += 1;
            v.listening = true;
            v.answering = false;
            v.config = Some(s.config.clone());
            v.stop_caption();
            if let Some(task) = v.answer.take() {
                task.abort();
            }
        }
        self.player.interact(true);
        self.overlay("正在听", LISTENING, "");
    }

    fn stop_listening(&self) {
        let idle = {
            let s = &mut *self.state.lock();
            let v = &mut s.voice;
            v.listening = false;
            v.config = None;
            v.generation += 1;
            v.stop_caption();
            let idle = !v.answering;
            if idle {
                s.close_overlay();
            }
            idle
        };
        if idle {
            self.player.interact(false);
            self.touch();
        }
    }

    /// Show what was said so far.
    fn caption(&self, pcm: Vec<u8>) {
        let Some(me) = self.me.upgrade() else { return };
        let mut s = self.state.lock();
        let config = s.voice.config.clone().unwrap_or_else(|| s.config.clone());
        let busy = s.voice.caption.as_ref().is_some_and(|task| !task.is_finished());
        if !config.shows_captions() || s.voice.answering || busy {
            return;
        }
        let generation = s.voice.generation;
        let task = tokio::spawn(async move {
            let heard = Loudness::of(&pcm);
            let recording = Arc::new(wav(&raise(pcm, heard)));
            let Ok(text) = me.ai.transcribe(&config, &recording, 12).await else { return };
            let mut s = me.state.lock();
            if s.voice.listening
                && s.voice.generation == generation
                && let Some(o) = &mut s.overlay
            {
                o.user = text;
                drop(s);
                me.touch();
            }
        });
        s.voice.caption = Some(task.abort_handle());
    }

    fn answer_recording(&self, pcm: Vec<u8>) {
        let mut s = self.state.lock();
        s.voice.listening = false;
        s.voice.stop_caption();
        drop(s);
        let heard = Loudness::of(&pcm);
        let decibels = Loudness::decibels;
        let (speech, peak) = (decibels(heard.speech), decibels(heard.peak));
        info!("录音 {:.1} 秒，说话 {speech:.0} dB，最响 {peak:.0} dB", heard.seconds);
        self.start_answer(Question::Sound(Arc::new(wav(&raise(pcm, heard)))));
    }

    /// Answer a typed question like a spoken one.
    pub fn ask(&self, text: &str) -> Res<()> {
        let text = text.trim();
        if text.is_empty() || chars(text) > 500 {
            return input("请输入要问的内容，最多 500 字。");
        }
        self.begin(Question::Text(text.to_string()))
    }

    /// Ask one of the user's own addresses, for example by a key.
    pub(super) fn run_endpoint(&self, id: &str) -> Res<()> {
        let query = self.queries.find(id).ok_or_else(|| Fail::Input("这个接口已经被删除。".into()))?;
        if !query.is_simple() {
            return input(format!("“{}”需要先说明要查什么，不能直接用按键触发。", query.name));
        }
        self.begin(Question::Endpoint(Box::new(query)))
    }

    pub(super) fn repeat_answer(&self) -> Res<()> {
        if self.state.lock().voice.last.is_none() { Ok(()) } else { self.begin(Question::Again) }
    }

    fn begin(&self, question: Question) -> Res<()> {
        if self.state.lock().voice.listening {
            return input("正在听语音，请稍后再试。");
        }
        self.listen();
        self.state.lock().voice.listening = false;
        self.start_answer(question);
        Ok(())
    }

    /// Be quiet at once.
    pub(super) fn stop_talking(&self) {
        {
            let s = &mut *self.state.lock();
            if !s.voice.answering {
                return;
            }
            s.voice.generation += 1;
            s.voice.answering = false;
            if let Some(task) = s.voice.answer.take() {
                task.abort();
            }
            s.close_overlay();
        }
        self.player.interact(false);
        self.touch();
    }

    fn start_answer(&self, question: Question) {
        let Some(me) = self.me.upgrade() else { return };
        let mut s = self.state.lock();
        let config = s.voice.config.take().unwrap_or_else(|| s.config.clone());
        if s.voice.answering {
            return;
        }
        s.voice.answering = true;
        s.voice.generation += 1;
        let generation = s.voice.generation;
        let task = tokio::spawn(async move {
            me.converse(config, question, generation).await;
            let idle = {
                let s = &mut *me.state.lock();
                if s.voice.generation != generation {
                    return;
                }
                s.voice.answering = false;
                if !s.voice.listening {
                    s.close_overlay();
                }
                !s.voice.listening
            };
            if idle {
                me.player.interact(false);
            }
            me.touch();
        });
        s.voice.answer = Some(task.abort_handle());
    }

    async fn converse(&self, config: Arc<Config>, question: Question, generation: u64) {
        let started = Instant::now();
        if let Err(e) = self.try_converse(config, question, generation, started).await {
            warn!("语音处理失败：{e}");
            self.overlay("暂时无法处理", "", e.to_string());
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    }

    /// Earlier turns and facts for this request.
    fn recall(&self, config: &Config) -> (bool, Context) {
        if !config.memory_enabled || !self.config().memory_enabled {
            return (false, Context::default());
        }
        let mut budget = config.memory_chars;
        if !config.online_chat() {
            // Small local models lose the question in a long context.
            budget = budget.min(if config.audio_context >= 8192 { 5000 } else { 1800 });
        }
        match self.memory.all() {
            Ok(all) => (true, memory::for_model(&all, config.memory_turns, budget)),
            Err(_) => {
                warn!("无法读取对话记忆，本轮继续正常对话。");
                (false, Context::default())
            }
        }
    }

    async fn try_converse(
        &self, config: Arc<Config>, question: Question, generation: u64, started: Instant,
    ) -> Res<()> {
        let epoch = self.memory_epoch();
        let (memory, context) = self.recall(&config);
        let mut tools = self.model_tools(&config);
        tools.extend(self.mcp.available());
        let mut ready = None;
        let (text, heard, choice) = match question {
            Question::Text(text) => (text, None, None),
            Question::Endpoint(query) => {
                let name = query.name.clone();
                ready = Some(Ready::Ask(query));
                (name, None, None)
            }
            Question::Again => {
                let Some((text, reply)) = self.state.lock().voice.last.clone() else { return Ok(()) };
                ready = Some(Ready::Say(reply));
                (text, None, None)
            }
            Question::Sound(recording) => {
                let heard = self.understand(&config, &recording, &context, &tools).await?;
                info!("语音识别完成，用时 {:.2} 秒", started.elapsed().as_secs_f64());
                heard
            }
        };
        self.overlay("正在思考", text.clone(), "正在处理…");
        let request = Request { config: config.clone(), text: text.clone(), context, epoch };
        let spontaneous = ready.is_none();
        let (voice, spoken) = mpsc::channel(32);
        // Speaking starts with the first sentence while the rest of the answer
        // is still being written.
        let answer = async {
            let answer = match ready {
                Some(Ready::Say(reply)) => Ok(Answer::Say(reply)),
                Some(Ready::Ask(query)) => Ok(Answer::Say(self.answer_endpoint(&request, &query).await)),
                None => self.respond(&request, tools, choice, heard, voice.clone()).await,
            };
            let result = match answer {
                Ok(Answer::Said(whole)) => Ok(whole),
                Ok(Answer::Say(reply)) => {
                    let reply = self.usable(&text, reply);
                    for sentence in sentences(&reply) {
                        let _ = voice.send(sentence).await;
                    }
                    Ok(reply)
                }
                Err(e) => Err(e),
            };
            drop(voice);
            result
        };
        let (reply, delivered) = tokio::join!(answer, self.deliver(&config, &text, spoken, started));
        let reply = reply?;
        self.state.lock().voice.last = Some((text.clone(), reply.clone()));
        if memory && spontaneous {
            let _turn = self.memory_turn.lock().await;
            let current = self.state.lock().voice.generation == generation;
            if current
                && self.memory_epoch() == epoch
                && self.config().memory_enabled
                && self.memory.append(&text, &reply).is_err()
            {
                warn!("无法保存本轮对话记忆。");
            }
        }
        if let Err(e) = delivered {
            // The answer is worth reading even if it cannot be heard.
            warn!("语音播报失败：{e}");
            self.overlay("无法播报，请看文字", text, crate::util::clip(&reply, PAGE));
            tokio::time::sleep(Duration::from_millis(2500 + 110 * chars(&reply).min(PAGE) as u64)).await;
        }
        Ok(())
    }

    /// Turn a recording into words, and with some models already an answer.
    async fn understand(
        &self, config: &Config, recording: &Recording, context: &Context, tools: &[Value],
    ) -> Res<(String, Option<String>, Option<Choice>)> {
        let source = config.audio_source(Role::Asr);
        let direct = !config.online_chat() && source == "local" && config.voice_mode == "audio-direct";
        let shown = {
            let s = self.state.lock();
            s.overlay.as_ref().map(|o| o.user.clone()).filter(|u| !u.is_empty() && u != LISTENING)
        };
        let status = if direct {
            "正在听懂并回答…"
        } else if source == "muse" {
            "Muse 正在转写…"
        } else {
            "正在识别…"
        };
        self.overlay(if direct { "正在思考" } else { "正在识别" }, shown.unwrap_or_else(|| status.into()), "");
        if direct {
            return self.hear(config, recording, context, tools).await;
        }
        Ok((self.ai.transcribe(config, recording, 30).await?, None, None))
    }

    /// Never answer with nothing or with the question itself.
    fn usable(&self, text: &str, reply: String) -> String {
        if transcript_key(&reply).is_empty() || transcript_key(&reply) == transcript_key(text) {
            return "抱歉，我听到了，但暂时无法回答，请换个说法再试一次。".into();
        }
        reply
    }

    /// Let one model listen and answer. A transcript that repeats an earlier
    /// turn is checked, because these models tend to copy from the history.
    async fn hear(
        &self, config: &Config, recording: &Recording, context: &Context, tools: &[Value],
    ) -> Res<(String, Option<String>, Option<Choice>)> {
        let heard = match self.ai.hear(config, recording, context, tools).await {
            Ok(heard) => heard,
            Err(e) => {
                info!("直答转写无效，改用独立识别当前录音：{e}");
                return Ok((self.ai.transcribe(config, recording, 30).await?, None, None));
            }
        };
        let key = transcript_key(&heard.text);
        if !key.is_empty() && context.turns.iter().any(|t| transcript_key(&t.transcript) == key) {
            let checked = self.ai.transcribe(config, recording, 30).await?;
            if transcript_key(&checked) != key {
                info!("独立识别纠正了与历史重复的转写。");
                return Ok((checked, None, None));
            }
        }
        Ok((heard.text, heard.reply, heard.choice))
    }

    /// Speak sentences as they arrive and keep the panel at the right place.
    async fn deliver(
        &self, config: &Config, user: &str, mut spoken: mpsc::Receiver<String>, started: Instant,
    ) -> Res<()> {
        let speaker = self.app().speaker;
        let speaking = Speaking::new(&self.ai, &self.audio, config, &speaker);
        // Each sentence with the second at which it is heard.
        let script: Mutex<Vec<(f64, String)>> = Mutex::default();
        let speak = async {
            let mut result = Ok(());
            while let Some(sentence) = spoken.recv().await {
                let first = script.lock().is_empty();
                script.lock().push((speaking.queued_seconds(), sentence.clone()));
                let (_, heard) = speaking.progress().await;
                let shown = page(&script.lock(), heard);
                if first {
                    self.overlay("正在回答", user, shown)
                } else {
                    self.set_reply(&shown)
                }
                if result.is_ok() {
                    result = speaking.say(&sentence).await;
                    if first && let Some(began) = speaking.began() {
                        info!("从提问到开始播报 {:.2} 秒", (began - started).as_secs_f64());
                    }
                }
            }
            result?;
            if script.lock().is_empty() { Ok(()) } else { speaking.finish().await }
        };
        let follow = async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let (_, heard) = speaking.progress().await;
                let shown = page(&script.lock(), heard);
                if !shown.is_empty() {
                    self.set_reply(&shown);
                }
            }
        };
        tokio::select! {
            result = speak => result,
            _ = follow => service("音箱播放失败。"),
        }
    }
}

/// The part of the answer that belongs to a moment of the speech.
fn page(script: &[(f64, String)], heard: f64) -> String {
    let current = script.partition_point(|(start, _)| *start <= heard + 0.05).saturating_sub(1);
    let mut pages: Vec<(usize, String)> = Vec::new();
    for (i, (_, sentence)) in script.iter().enumerate() {
        match pages.last_mut() {
            Some((_, page)) if chars(page) + chars(sentence) < PAGE => join(page, sentence),
            _ => pages.push((i, sentence.clone())),
        }
    }
    pages.into_iter().take_while(|(first, _)| *first <= current).last().map(|(_, page)| page).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_follow_the_speech() {
        let long = |c: &str| c.repeat(39) + "。";
        let script = vec![(0.0, long("一")), (5.0, long("二")), (10.0, long("三")), (15.0, long("四"))];
        assert_eq!(page(&script, 0.0), long("一") + &long("二"));
        assert_eq!(page(&script, 9.0), long("一") + &long("二"));
        assert_eq!(page(&script, 10.0), long("三") + &long("四"));
        assert_eq!(page(&script, 99.0), long("三") + &long("四"));
        assert_eq!(page(&[], 3.0), "");
        assert_eq!(page(&[(0.0, "好".into())], 0.0), "好");
    }
}
