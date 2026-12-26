//! The dashboard: what is shown, what every key does and when data is fetched.
//!
//! All state sits behind one lock that is only held for short, synchronous
//! steps. Slow work runs in tasks that report back through the same steps.

pub mod agent;
mod cards;
mod choose;
pub mod devices;
pub mod music;
mod notes;
pub mod pages;
pub mod shelves;
pub mod tools;
pub mod voice;
mod wishes;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use log::warn;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex as Turn, Notify, watch};
use tokio::task::JoinHandle;

use crate::ai::ollama::Loaded;
use crate::ai::{Ai, keys::Keys};
use crate::audio::Audio;
use crate::config::{Config, MIMO_AUDIO_MODELS};
use crate::covers::Covers;
use crate::http::Http;
use crate::mcp;
use crate::memory::Memory;
use crate::music::library::Library;
use crate::music::player::Player;
use crate::music::server::Server;
use crate::music::web::Web;
use crate::paths::Paths;
use crate::queries::Queries;
use crate::quotes::{self, History, Quote, own, public::Market};
use crate::render::scene::{Clock, Jump, Volume};
use crate::render::store::Frames;
use crate::settings::AppSettings;
use crate::sources::Sources;
use crate::util::{Fail, Res};
use crate::weather::{self, places::Places};
use devices::{RemoteState, SeenScreen};
use music::Found;
use notes::Notes;
use pages::{NOTE_AHEAD, Page, SHARED, View};
use shelves::{Shelf, Stocks};
use tools::ToolLog;
use voice::Voice;

pub use devices::{ScreenInfo, Standing};

/// A cover makes the panel flash, so it follows the song a little later.
const COVER_DELAY: Duration = Duration::from_millis(400);
const QUOTES_EVERY: Duration = Duration::from_secs(30);
const HISTORY_EVERY: Duration = Duration::from_secs(120);
const WEATHER_ENTRY: Duration = Duration::from_secs(60);
const WEATHER_VISIBLE: Duration = Duration::from_secs(300);
const WEATHER_EVERY: Duration = Duration::from_secs(900);
/// A city whose weather could not be read is tried again sooner.
const WEATHER_AGAIN: Duration = Duration::from_secs(60);
const MODELS_EVERY: Duration = Duration::from_secs(30);

/// The conversation shown while the user talks and listens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Overlay {
    pub title: &'static str,
    pub user: String,
    pub reply: String,
}

pub struct State {
    pub config: Arc<Config>,
    pub app: AppSettings,
    /// What the screens show, by their names; see `pages`.
    views: HashMap<String, View>,
    /// Prices in the order they are shown.
    quotes: Vec<Quote>,
    quote_error: String,
    histories: HashMap<String, History>,
    weathers: HashMap<String, weather::Entry>,
    facts: HashMap<String, cards::Fact>,
    found: Arc<Vec<Found>>,
    /// The songs the list shows, once somebody chose any.
    shelf: Option<Shelf>,
    /// What the sources offer when nobody searches.
    stocks: Stocks,
    /// The source the user switched to, and whether nothing was played since.
    source: Option<&'static str>,
    switched: bool,
    /// Shown beside the song list: what is going on or went wrong.
    list_message: String,
    search_message: String,
    search: Option<(u64, tokio::task::AbortHandle)>,
    searches: u64,
    overlay: Option<Overlay>,
    volume: Option<(Volume, Instant)>,
    /// How loud the music was when somebody last asked or changed it.
    loudness: Option<Volume>,
    /// Music on a NOTE4 is silent until somebody changes its volume.
    note_muted: bool,
    /// Where somebody goes in the song, shown for a moment like the volume.
    jump: Option<(Jump, Instant)>,
    screens: BTreeMap<String, SeenScreen>,
    remotes: HashMap<String, RemoteState>,
    /// Why a NOTE4 is not connected, or empty; see `notes`.
    notes: HashMap<String, &'static str>,
    voice: Voice,
    memory_epoch: u64,
    loaded: Loaded,
    minute: i8,
    /// When each kind of data was last asked for.
    asked: HashMap<Ask, Instant>,
    busy: HashSet<Ask>,
}

impl State {
    fn new(config: Config, app: AppSettings, stocks: Stocks) -> Self {
        Self {
            views: HashMap::from([(SHARED.to_string(), View::new(SHARED))]),
            quotes: config.quotes.iter().map(quotes::blank).collect(),
            config: Arc::new(config),
            app,
            quote_error: String::new(),
            histories: HashMap::new(),
            weathers: HashMap::new(),
            facts: HashMap::new(),
            found: Arc::default(),
            shelf: None,
            stocks,
            source: None,
            switched: false,
            list_message: String::new(),
            search_message: String::new(),
            search: None,
            searches: 0,
            overlay: None,
            volume: None,
            loudness: None,
            note_muted: false,
            jump: None,
            screens: BTreeMap::new(),
            remotes: HashMap::new(),
            notes: HashMap::new(),
            voice: Voice::default(),
            memory_epoch: 0,
            loaded: Loaded { status: "未获取".into(), ..Default::default() },
            minute: -1,
            asked: HashMap::new(),
            busy: HashSet::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Ask {
    Quotes,
    Models,
    History(String),
    Weather(String),
    /// The value of one of the user's own interfaces, by its identifier.
    Fact(String),
}

pub struct Core {
    me: Weak<Core>,
    pub paths: Paths,
    pub http: Arc<Http>,
    pub ai: Ai,
    pub audio: Arc<Audio>,
    pub player: Arc<Player>,
    pub memory: Memory,
    pub mcp: Arc<mcp::Manager>,
    pub queries: Queries,
    pub places: Places,
    pub sources: Sources,
    pub own_quotes: own::Store,
    pub frames: Frames,
    pub tool_log: ToolLog,
    covers: Covers,
    cover_files: PathBuf,
    state: Mutex<State>,
    /// Changes of the settings happen one after another.
    settings_turn: Mutex<()>,
    version: watch::Sender<u64>,
    /// The timer has to look again because something was scheduled.
    wake: Notify,
    memory_turn: Turn<()>,
    viewers: AtomicUsize,
    remote_tasks: Mutex<HashMap<String, JoinHandle<()>>>,
    notes: Notes,
    /// Loudness of music on a NOTE4 in percent. It may change while it plays.
    note_volume: Arc<AtomicU8>,
    web_action: Turn<()>,
}

/// Fields that decide which services are used, and so which keys are needed.
const SERVICES: [&str; 5] = ["ai_provider", "asr_provider", "tts_provider", "online_", "voice_mode"];

/// The player tells the core about every change.
fn make_player(
    me: &Weak<Core>, paths: &Paths, config: &Config, app: &AppSettings, http: &Arc<Http>, audio: &Arc<Audio>,
) -> Arc<Player> {
    let on_change = me.clone();
    let music = Arc::new(move || {
        if let Some(core) = on_change.upgrade() {
            core.music_changed();
        }
    });
    let on_account = me.clone();
    let account = Box::new(move || {
        if let Some(core) = on_account.upgrade() {
            core.touch();
        }
    });
    let web = Arc::new(Web::new(paths.file("music-sites"), &app.speaker, account));
    let library = Library::new(&config.music_dir, Some(paths.cache().join("library.json")));
    let server = Server::new(paths.file(".music-server-key"));
    let covers = paths.cache().join("covers");
    Player::new(audio.clone(), http.clone(), library, web, server, &config.music_server, covers, &app.speaker, music)
}

impl Core {
    pub fn new(paths: Paths, http: Http, app: AppSettings, audio: Audio) -> Arc<Self> {
        let config = Config::load(&paths);
        let http = Arc::new(http);
        let audio = Arc::new(audio);
        let cover_files = paths.cache().join("covers");
        let stocks = shelves::remembered(&paths.cache().join("charts.json"));
        let _ = std::fs::create_dir_all(&cover_files);
        forget_old_files(&cover_files);
        let mcp = Arc::new(mcp::Manager::new(http.clone(), &paths));
        Arc::new_cyclic(|me: &Weak<Self>| {
            let player = make_player(me, &paths, &config, &app, &http, &audio);
            let core = Self {
                me: me.clone(),
                memory: Memory::new(paths.memory()),
                queries: Queries::new(paths.custom_tools()),
                places: Places::new(paths.cache().join("places.json")),
                sources: Sources::new(paths.source_keys()),
                own_quotes: own::Store::new(paths.own_quotes()),
                ai: Ai::new(http.clone(), Keys::new(&paths)),
                http,
                audio,
                player,
                mcp,
                frames: Frames::default(),
                tool_log: ToolLog::default(),
                covers: Covers::default(),
                cover_files,
                state: Mutex::new(State::new(config.clone(), app, stocks)),
                settings_turn: Mutex::new(()),
                version: watch::Sender::new(0),
                wake: Notify::new(),
                memory_turn: Turn::new(()),
                viewers: AtomicUsize::new(0),
                remote_tasks: Mutex::default(),
                notes: Notes::default(),
                note_volume: Arc::default(),
                web_action: Turn::new(()),
                paths,
            };
            core.sync_views(&config);
            core.sync_sound();
            core.refresh_secrets();
            core
        })
    }

    pub fn config(&self) -> Arc<Config> {
        self.state.lock().config.clone()
    }

    pub fn app(&self) -> AppSettings {
        self.state.lock().app.clone()
    }

    /// Tell every screen that something changed.
    pub fn touch(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    pub fn versions(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    fn spawn<F: Future<Output = ()> + Send + 'static>(&self, work: impl FnOnce(Arc<Self>) -> F) {
        if let Some(me) = self.me.upgrade() {
            tokio::spawn(work(me));
        }
    }

    /// Secrets that must never be stored with a conversation.
    pub fn refresh_secrets(&self) {
        let mut secrets = self.ai.keys.all();
        secrets.extend(self.queries.secrets());
        secrets.extend(self.own_quotes.secrets());
        secrets.extend(self.sources.secrets());
        secrets.push(self.player.server.password());
        secrets.retain(|s| !s.is_empty());
        self.memory.set_secrets(secrets);
    }

    // ------------------------------------------------------------ timer

    /// Run the timer and the remotes until the program ends.
    pub async fn run(self: Arc<Self>) {
        self.sync_remotes();
        self.sync_notes();
        self.spawn(|me| async move {
            me.player.rescan(Duration::ZERO).await;
            me.touch();
        });
        self.spawn(|me| async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                me.player.web.tidy().await;
                me.mcp.tidy().await;
            }
        });
        loop {
            let wait = self.tick();
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    /// Do everything that is due and say how long nothing else will be.
    fn tick(&self) -> Duration {
        let now = Instant::now();
        let clock = Clock::now();
        let viewers = self.viewers.load(Ordering::Relaxed) > 0;
        let line = self.player.next_line_in(0.0);
        let line_ahead = self.player.next_line_in(NOTE_AHEAD);
        let music = self.player.snapshot();
        let cover = self.playing_cover(&music);
        let mut next = Duration::from_secs(3600);
        let mut changed = false;
        let mut due = |deadline: Instant| {
            let left = deadline.saturating_duration_since(now);
            if !left.is_zero() {
                next = next.min(left);
            }
            left.is_zero()
        };
        let mut asks = Vec::new();
        {
            let s = &mut *self.state.lock();
            if s.volume.is_some_and(|(_, until)| due(until)) {
                s.volume = None;
                changed = true;
            }
            if s.jump.is_some_and(|(_, until)| due(until)) {
                s.jump = None;
                changed = true;
            }
            for v in s.views.values_mut() {
                if v.now_cover_due.is_some_and(&mut due) {
                    v.now_cover_due = None;
                    v.now_cover = cover.clone();
                    changed = true;
                }
            }
            changed |= Self::check_screens(&mut s.screens, &s.config, &mut due);
            // Nothing is fetched while nobody is looking.
            let mut shown: Vec<String> = Vec::new();
            for screen in &s.config.screens {
                let view = if s.views.contains_key(&screen.id) { screen.id.as_str() } else { SHARED };
                let online = s.screens.get(&screen.id).is_some_and(|seen| seen.online);
                if online && !shown.iter().any(|v| v == view) {
                    shown.push(view.to_string());
                }
            }
            if viewers && !shown.iter().any(|v| v == SHARED) {
                shown.push(SHARED.to_string());
            }
            if !shown.is_empty() {
                if clock.minute != s.minute {
                    s.minute = clock.minute;
                    changed = true;
                }
                let seconds = crate::localtime::now().second().clamp(0, 59) as u64;
                due(now + Duration::from_millis((60 - seconds) * 1000 + 20));
                changed |= s.rest(&shown, music.playing, &mut due);
                if shown.iter().any(|name| s.seen(name).page == Page::Music && !s.talks_on(name)) {
                    for line in line.into_iter().chain(line_ahead.filter(|_| s.config.has_note())) {
                        changed |= line.is_zero();
                        due(now + line + Duration::from_millis(15));
                    }
                }
                for (ask, every) in s.wanted(&shown, viewers) {
                    let last = s.asked.get(&ask).copied();
                    if last.is_none_or(|t| due(t + every)) && s.begin(&ask) {
                        asks.push(ask);
                    }
                }
            }
        }
        for ask in asks {
            self.fetch(ask);
        }
        if changed {
            self.touch();
        }
        next.max(Duration::from_millis(5))
    }

    /// Ask for something now unless it was asked for within `age`.
    fn want(&self, ask: Ask, age: Duration) {
        let begin = {
            let mut s = self.state.lock();
            let fresh = s.asked.get(&ask).is_some_and(|t| t.elapsed() < age);
            !fresh && s.begin(&ask)
        };
        if begin {
            self.fetch(ask);
        }
    }

    fn fetch(&self, ask: Ask) {
        self.spawn(|me| async move {
            match &ask {
                Ask::Quotes => me.load_quotes().await,
                Ask::Models => {
                    let loaded = me.ai.loaded_models(&me.config()).await;
                    let mut s = me.state.lock();
                    match loaded {
                        Some(loaded) => s.loaded = loaded,
                        None => {
                            s.loaded = Loaded { status: "本机模型服务没有运行".into(), ..Default::default() }
                        }
                    }
                }
                Ask::History(symbol) => me.load_history(symbol).await,
                Ask::Weather(city) => me.load_weather(city).await,
                Ask::Fact(id) => me.load_fact(id).await,
            }
            me.state.lock().busy.remove(&ask);
            me.touch();
            me.wake.notify_one();
        });
    }

    /// Read all prices again. One that cannot be read keeps its last value.
    /// What is needed to ask for public prices.
    pub fn market<'a>(&'a self, config: &'a Config) -> Market<'a> {
        Market { http: &self.http, sources: &self.sources, config }
    }

    /// Fetch again after a service was chosen or got a key.
    pub fn sources_changed(&self) {
        self.state.lock().asked.retain(|ask, _| matches!(ask, Ask::Models));
        self.refresh_secrets();
        self.wake.notify_one();
        self.touch();
    }

    pub async fn load_quotes(&self) {
        let config = self.config();
        let added: Vec<&str> =
            config.quotes.iter().map(|q| q.id.as_str()).filter(|id| id.starts_with(own::PREFIX)).collect();
        let own = async {
            if config.asset_url.is_empty() {
                return Some(Vec::new());
            }
            let rows = quotes::fetch_quotes(&self.http, &config.asset_url).await?;
            Some(quotes::selected(rows, &config.asset_symbols))
        };
        let (public, added, own) = tokio::join!(
            quotes::public::fetch(self.market(&config), &config.quotes),
            self.own_quotes.fetch(&self.http, &added),
            own
        );
        let s = &mut *self.state.lock();
        if s.config.quotes != config.quotes
            || s.config.asset_url != config.asset_url
            || s.config.asset_symbols != config.asset_symbols
        {
            return;
        }
        let is_public = |q: &Quote| config.quotes.iter().any(|p| p.id == quotes::symbol(q));
        let (old_public, old_own): (Vec<Quote>, Vec<Quote>) = s.quotes.drain(..).partition(is_public);
        let mut missing = 0;
        for (symbol, quote) in config.quotes.iter().zip(public) {
            let quote = quote.or_else(|| added.iter().find(|q| quotes::symbol(q) == symbol.id).cloned());
            missing += quote.is_none() as usize;
            let known = || old_public.iter().find(|q| quotes::symbol(q) == symbol.id).cloned();
            s.quotes.push(quote.or_else(known).unwrap_or_else(|| quotes::blank(symbol)));
        }
        let own_failed = own.is_none();
        s.quotes.extend(own.unwrap_or(old_own));
        s.quote_error = if own_failed {
            "自己的行情服务连接不上，请检查地址。".into()
        } else if missing > 0 && missing == config.quotes.len() {
            "行情暂时连接不上，显示的是上次的数据。".into()
        } else if missing > 0 {
            "部分行情暂时没有数据。".into()
        } else {
            String::new()
        };
    }

    pub async fn load_history(&self, symbol: &str) {
        let (config, quote, interval) = {
            let s = self.state.lock();
            let find = |symbol: &str| s.quotes.iter().find(|q| quotes::symbol(q) == symbol);
            let source = quotes::converted_metal(symbol).unwrap_or(symbol);
            let interval = find(source).and_then(|q| q.get("effective_interval_seconds")).and_then(Value::as_f64);
            (s.config.clone(), find(symbol).cloned(), interval)
        };
        let public = config.quotes.iter().any(|q| q.id == symbol);
        let fetched = if symbol.starts_with(own::PREFIX) {
            self.own_quotes.history(symbol)
        } else if public {
            quotes::public::history(self.market(&config), quote.as_ref(), symbol).await
        } else {
            quotes::fetch_history(&self.http, &config.asset_url, symbol, interval).await
        };
        let mut s = self.state.lock();
        if public || s.config.asset_url == config.asset_url {
            let previous = s.histories.get(symbol).cloned().unwrap_or_default();
            s.histories.insert(symbol.to_string(), quotes::keep_better(&previous, fetched));
        }
    }

    async fn load_weather(&self, city: &str) {
        let first = {
            let mut s = self.state.lock();
            let entry = s.weathers.entry(city.to_string()).or_default();
            entry.loading = true;
            entry.data.is_none()
        };
        if first {
            self.touch();
        }
        let config = self.config();
        let result = weather::fetch(&self.http, &self.places, &self.sources, &config, city).await;
        let mut s = self.state.lock();
        if !s.config.cities.iter().any(|c| c == city) {
            s.weathers.remove(city);
            return;
        }
        let entry = s.weathers.entry(city.to_string()).or_default();
        entry.loading = false;
        match result {
            Ok(report) => {
                entry.error.clear();
                entry.data = Some(report);
            }
            Err(e) => {
                warn!("{city}：{}", e.0);
                entry.error = e.0;
            }
        }
    }

    // ---------------------------------------------------------- settings

    /// Change the given settings and leave all others as they are.
    pub fn set_config(&self, data: &Value) -> Res<Value> {
        let _turn = self.settings_turn.lock();
        let old = self.config();
        let config = old.with(data)?;
        let fields = data.as_object();
        let services = fields.is_some_and(|m| m.keys().any(|k| SERVICES.iter().any(|s| k.starts_with(s))));
        let keys = if services { Some(self.ai.keys.plan(&config, data)?) } else { None };
        if config != *old {
            config.save(&self.paths)?;
        }
        if let Some(keys) = keys {
            self.ai.keys.apply(keys)?;
        }
        if let Some(password) = data["music_server"]["password"].as_str().filter(|p| !p.is_empty()) {
            self.player.server.set_password(&config.music_server, password)?;
        }
        self.refresh_secrets();
        self.adopt(&old, &config);
        let mut answer = json!({"config": config});
        answer.as_object_mut().expect("an object").extend(self.ai.keys.status(&config));
        Ok(answer)
    }

    /// Let everything that depends on the settings follow a change.
    fn adopt(&self, old: &Config, config: &Config) {
        let mut forget = false;
        {
            let s = &mut *self.state.lock();
            s.config = Arc::new(config.clone());
            if old.memory_enabled != config.memory_enabled {
                s.memory_epoch += 1;
                forget = !config.memory_enabled;
            }
            if old.quotes != config.quotes
                || old.asset_url != config.asset_url
                || old.asset_symbols != config.asset_symbols
            {
                s.asked.remove(&Ask::Quotes);
                s.busy.remove(&Ask::Quotes);
                // Show the new order at once, with what is known.
                let known = std::mem::take(&mut s.quotes);
                let find = |id: &str| known.iter().find(|q| quotes::symbol(q) == id).cloned();
                let public = config.quotes.iter().map(|q| find(&q.id).unwrap_or_else(|| quotes::blank(q)));
                s.quotes = public.collect();
                s.quote_error.clear();
            }
            if old.share_source != config.share_source
                || old.rate_source != config.rate_source
                || old.coin_source != config.coin_source
                || old.weather_source != config.weather_source
            {
                s.asked.retain(|ask, _| matches!(ask, Ask::Models));
            }
            if old.asset_url != config.asset_url {
                s.histories.clear();
                s.asked.retain(|ask, _| !matches!(ask, Ask::History(_)));
            }
            if old.ollama_url != config.ollama_url {
                s.asked.remove(&Ask::Models);
            }
            s.weathers.retain(|city, _| config.cities.contains(city));
            s.asked.retain(|ask, _| !matches!(ask, Ask::Weather(city) if !config.cities.contains(city)));
            let more = !s.split_cards().1.is_empty();
            for v in s.views.values_mut() {
                v.city = v.city.min(config.cities.len() - 1);
                if !more {
                    v.leave_more();
                }
            }
        }
        if old.screens != config.screens || old.main_screen != config.main_screen {
            self.sync_views(config);
            self.sync_notes();
        }
        if old.remotes != config.remotes || old.find_remotes != config.find_remotes {
            self.sync_remotes();
        }
        if forget && self.memory.set_pending("", "auto").is_err() {
            warn!("清除待重试点歌失败。");
        }
        if old.screens != config.screens || old.music_screen != config.music_screen {
            self.sync_sound();
        }
        if old.music_server != config.music_server {
            self.player.set_server(&config.music_server);
        }
        if self.player.library.set_dir(&config.music_dir) {
            self.spawn(|me| async move {
                me.player.rescan(Duration::ZERO).await;
                me.touch();
            });
        }
        self.wake.notify_one();
        self.touch();
    }

    pub fn set_app(&self, app: AppSettings) {
        let old = std::mem::replace(&mut self.state.lock().app, app.clone());
        if old.speaker != app.speaker {
            self.sync_sound();
        }
        self.touch();
    }

    // -------------------------------------------------------------- page

    /// As if nobody had touched any screen for this long; for tests.
    pub fn pretend_idle(&self, time: Duration) {
        for v in self.state.lock().views.values_mut() {
            v.used = v.used.checked_sub(time).unwrap_or(v.used);
        }
    }

    pub fn viewer(self: &Arc<Self>) -> Viewer {
        self.viewers.fetch_add(1, Ordering::Relaxed);
        self.wake.notify_one();
        Viewer(self.clone())
    }

    /// What is shown of a running conversation.
    pub fn conversation(&self) -> Option<Overlay> {
        self.state.lock().overlay.clone()
    }

    /// The state as the page needs it, in parts that can be sent separately.
    pub fn snapshot(&self) -> Vec<(&'static str, Value)> {
        let music = self.player.snapshot();
        let library = &self.player.library;
        let accounts: serde_json::Map<String, Value> = crate::music::online::Provider::WEB
            .iter()
            .map(|p| (p.key().to_string(), json!(self.player.web.account(*p))))
            .collect();
        let tracks = library.tracks();
        let library = json!({"count": tracks.len(), "folder": library.has_folder()});
        let server_ready = self.player.server.is_ready(&self.player.server_config());
        let waiting = self.pending_music().map(|p| p.query);
        let s = &*self.state.lock();
        let config = &s.config;
        let weather: serde_json::Map<String, Value> = s
            .weathers
            .iter()
            .map(|(city, e)| (city.clone(), json!({"data": e.data, "error": e.error, "loading": e.loading})))
            .collect();
        let mut parts = vec![
            ("page", json!(s.seen(SHARED).page)),
            ("config", json!(**config)),
            ("quotes", json!(s.quotes)),
            ("quote_error", json!(s.quote_error)),
            ("weather", Value::Object(weather)),
            ("music", json!(music)),
            ("loudness", json!(s.loudness)),
            (
                "music_search",
                json!({
                "results": s.found.iter().map(Found::public).collect::<Vec<_>>(), "busy": s.search.is_some(),
                "message": s.search_message, "waiting": waiting}),
            ),
            ("music_shelf", json!(s.shelf(&tracks).key())),
            ("music_shelves", s.shelves_state()),
            ("library", library),
            ("places", s.places_state()),
            ("facts", s.facts_state()),
            ("music_accounts", Value::Object(accounts)),
            ("music_server_ready", json!(server_ready)),
            ("model_memory", json!(s.loaded)),
            ("tools_refused", json!(self.ai.refuses_tools(config))),
            ("talk", json!(s.overlay)),
            ("audio_chat_models", json!(MIMO_AUDIO_MODELS)),
            ("screens", Self::screens_state(s)),
            ("waiting", Self::waiting_state(s)),
            ("remotes", Self::remotes_state(s)),
            ("app", json!(s.app)),
        ];
        let status = self.ai.keys.status(config);
        for name in ["online_key_configured", "online_asr_key_configured", "online_tts_key_configured"] {
            parts.push((name, status.get(name).cloned().unwrap_or(Value::Null)));
        }
        parts
    }

    /// One line for the tray.
    pub fn summary(&self) -> String {
        let music = self.player.snapshot();
        let screens = match self.screens_online() {
            0 => "没有连接屏幕".to_string(),
            1 => "屏幕已连接".to_string(),
            n => format!("{n} 块屏幕已连接"),
        };
        if music.playing && !music.title.is_empty() { format!("{screens} · ♪ {}", music.title) } else { screens }
    }

    pub async fn close(&self) {
        for (_, task) in self.remote_tasks.lock().drain() {
            task.abort();
        }
        self.close_notes().await;
        self.player.close().await;
    }
}

/// A connected control page. Data is only refreshed while somebody looks.
pub struct Viewer(Arc<Core>);

impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.viewers.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Covers of songs that were not played for two weeks can be fetched again.
fn forget_old_files(folder: &std::path::Path) {
    let old = |entry: &std::fs::DirEntry| {
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        age.is_some_and(|age| age > Duration::from_secs(14 * 86_400))
    };
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten().filter(old) {
        let _ = std::fs::remove_file(entry.path());
    }
}

impl State {
    /// Reserve a request; false while the same one is still running.
    fn begin(&mut self, ask: &Ask) -> bool {
        if !self.busy.insert(ask.clone()) {
            return false;
        }
        self.asked.insert(ask.clone(), Instant::now());
        true
    }

    /// Identifier of the price at a position of the page.
    fn symbol(&self, index: usize) -> Option<String> {
        let quote = self.quotes.get(index.min(self.quotes.len().checked_sub(1)?))?;
        Some(quotes::symbol(quote).to_string()).filter(|s| !s.is_empty())
    }

    /// Data for the pages that are visible, and how old it may be.
    fn wanted(&self, shown: &[String], viewers: bool) -> Vec<(Ask, Duration)> {
        let cards: Vec<&str> = self.config.home.iter().map(|t| t.kind.as_str()).collect();
        let (mut quotes, mut weather) = (viewers, viewers);
        let mut cities: Vec<usize> = Vec::new();
        let views = shown.iter().filter_map(|name| self.views.get(name));
        let mut want: Vec<(Ask, Duration)> = self.wanted_facts(views, viewers).collect();
        for v in shown.iter().filter_map(|name| self.views.get(name)) {
            let needs = v.needs(&cards);
            quotes |= needs.0;
            weather |= needs.1;
            match v.page {
                Page::Weather => cities.push(v.city),
                Page::Assets => want.extend(self.symbol(v.asset).map(|s| (Ask::History(s), HISTORY_EVERY))),
                _ => {}
            }
        }
        if quotes && !(self.config.quotes.is_empty() && self.config.asset_url.is_empty()) {
            want.push((Ask::Quotes, QUOTES_EVERY));
        }
        if viewers {
            want.push((Ask::Models, MODELS_EVERY));
        }
        if weather {
            for (i, city) in self.config.cities.iter().enumerate() {
                let failed = self.weathers.get(city).is_some_and(|e| !e.error.is_empty());
                let every = match () {
                    _ if failed => WEATHER_AGAIN,
                    _ if cities.contains(&i) => WEATHER_VISIBLE,
                    _ => WEATHER_EVERY,
                };
                want.push((Ask::Weather(city.clone()), every));
            }
        }
        want
    }

    /// Return screens that nobody used for a while to the page chosen for that.
    fn rest(&mut self, shown: &[String], playing: bool, due: &mut dyn FnMut(Instant) -> bool) -> bool {
        if self.config.idle_page.is_empty() || self.overlay.is_some() {
            return false;
        }
        let target = Page::named(&self.config.idle_page);
        let after = Duration::from_secs(self.config.idle_minutes as u64 * 60);
        let mut changed = false;
        for name in shown {
            let Some(v) = self.views.get_mut(name).filter(|v| !v.is_fixed() && v.page != target) else { continue };
            // Somebody may be following the lyrics.
            let listening = playing && v.page == Page::Music;
            if !listening && due(v.used + after) {
                changed |= v.open(target);
            }
        }
        changed
    }
}

impl From<weather::WeatherError> for Fail {
    fn from(e: weather::WeatherError) -> Self {
        Fail::Service(e.0)
    }
}
