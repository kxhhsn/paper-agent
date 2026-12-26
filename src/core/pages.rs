//! What each screen shows, and what keys and touches do there.
//!
//! The main screen and those that follow it share one view, which the remote
//! and the control page move as well. A screen with pages of its own or a fixed
//! one has a view of its own.

use std::time::{Duration, Instant};

use serde::Serialize;

use super::cards::Behind;
use super::{Ask, Core, State, music};
use crate::audio::VolumeKey;
use crate::config::SHOWS;
use crate::covers;
use crate::intents::MusicAction;
use crate::music::player::Snapshot;
use crate::render::Panel;
use crate::render::canvas::Rect;
use crate::render::home::{card_towards, home_cards, more_cards, song_buttons};
use crate::render::pages::{BACK, BAR, LIST_ROWS, MENU, MUSIC_COVER, PLAYBACK, TIME, list_row, list_tabs};
use crate::render::scene::{self, Card, Clock, Frame, Jump, Scene};
use crate::util::{Res, input};
use crate::{quotes, weather};

/// Down to here a touch beside the cover means the name of the song.
const SONG_NAME: i32 = 260;

/// What the buttons below a song do.
const PLAYBACK_KEYS: [&str; 7] =
    ["volume_down", "music_previous", "music_rewind", "music_toggle", "music_forward", "music_next", "volume_up"];

/// Name of the view of the main screen, which follows the remote and the
/// control page.
pub const SHARED: &str = "";

/// Seconds one press goes forward or back in a song.
const JUMP: f64 = 10.0;

/// Seconds a NOTE4 needs to show something new; it gets the lyrics earlier.
pub(super) const NOTE_AHEAD: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Home,
    /// The cards that have no room on the start page.
    More,
    Calendar,
    Clock,
    Assets,
    Weather,
    Music,
    MusicList,
}

impl Page {
    pub fn named(name: &str) -> Self {
        match name {
            "clock" => Self::Clock,
            "weather" => Self::Weather,
            "assets" => Self::Assets,
            "music" => Self::Music,
            "calendar" => Self::Calendar,
            _ => Self::Home,
        }
    }
}

pub struct View {
    show: String,
    /// The page to return to.
    base: Page,
    /// Only the base page is shown.
    fixed: bool,
    pub(super) page: Page,
    focus: usize,
    /// The same among the cards that have no room there, and whether the page
    /// was opened from those.
    more: usize,
    behind: bool,
    /// A song is started with the buttons of its card, so the page stays.
    stays: bool,
    /// How many months the calendar is away from this one.
    month: i32,
    /// Somebody used keys, so the selection has to be visible.
    keyed: bool,
    pub(super) city: usize,
    /// The coming days instead of the weather now.
    forecast: bool,
    pub(super) asset: usize,
    /// Selected row of the song list.
    pub(super) song: usize,
    /// Cover on the playback page and when the next one replaces it.
    pub(super) now_cover: Option<covers::Source>,
    pub(super) now_cover_due: Option<Instant>,
    /// Lyrics on a slow panel, which stay until all of them were sung.
    verse: Vec<String>,
    /// Last time somebody did something here.
    pub(super) used: Instant,
}

/// Stands for the start page as every screen would show it now, so that the
/// control page can arrange it whatever the screens are doing.
pub const START: &str = "start-page";

impl View {
    /// `show` is one of [`SHOWS`].
    pub fn new(show: &str) -> Self {
        debug_assert!(SHOWS.contains(&show));
        let base = Page::named(show);
        Self {
            show: show.to_string(),
            base,
            fixed: !matches!(show, "" | "own"),
            page: base,
            focus: 0,
            more: 0,
            behind: false,
            stays: false,
            month: 0,
            keyed: false,
            city: 0,
            forecast: false,
            asset: 0,
            song: 0,
            now_cover: None,
            now_cover_due: None,
            verse: Vec::new(),
            used: Instant::now(),
        }
    }

    pub(super) fn show(&self) -> &str {
        &self.show
    }

    pub(super) fn is_fixed(&self) -> bool {
        self.fixed
    }

    /// Whether this page can be shown here.
    fn allows(&self, page: Page) -> bool {
        !self.fixed || page == self.base || (self.base == Page::Music && page == Page::MusicList)
    }

    pub(super) fn open(&mut self, page: Page) -> bool {
        if !self.allows(page) {
            return false;
        }
        if self.page != page {
            self.forecast = false;
            self.month = 0;
            // A song and its list belong together.
            let music = [self.page, page].iter().all(|p| matches!(p, Page::Music | Page::MusicList));
            self.behind &= music;
        }
        self.page = page;
        true
    }

    pub(super) fn home(&mut self) {
        self.open(self.base);
    }

    /// All cards have room on the start page now.
    pub(super) fn leave_more(&mut self) {
        self.behind = false;
        if self.page == Page::More {
            self.home();
        }
    }

    /// Whoever starts a song usually wants to see it.
    pub(super) fn song_started(&mut self) {
        if !self.stays {
            self.open(Page::Music);
        }
    }

    /// Somebody uses the keys of the screen itself.
    pub(super) fn keyed(&mut self) -> Page {
        self.keyed = true;
        self.page
    }

    /// Whether the page shows prices or the weather of some city.
    pub(super) fn needs(&self, cards: &[&str]) -> (bool, bool) {
        let card = |name: &str| matches!(self.page, Page::Home | Page::More) && cards.contains(&name);
        let quotes = self.page == Page::Assets || card("assets");
        let weather = matches!(self.page, Page::Weather | Page::Clock) || card("weather");
        (quotes, weather)
    }
}

/// Which of the areas was touched.
fn touched(areas: &[Rect], (x, y): (i32, i32)) -> Option<usize> {
    areas.iter().position(|area| area.contains(x, y))
}

pub fn turn(index: usize, count: usize, forward: bool) -> usize {
    if forward { (index + 1) % count } else { (index + count - 1) % count }
}

impl State {
    /// The named view, or the shared one if there is none of that name.
    pub(super) fn view(&mut self, name: &str) -> &mut View {
        let name = if self.views.contains_key(name) { name } else { SHARED };
        self.views.get_mut(name).expect("the shared view always exists")
    }

    pub(super) fn seen(&self, name: &str) -> &View {
        self.views.get(name).unwrap_or(&self.views[SHARED])
    }

    /// Whether a conversation is shown there. Who asks with a screen sees the
    /// answer on it, even if it has a fixed page; others are not disturbed.
    pub(super) fn talks_on(&self, view: &str) -> bool {
        self.overlay.is_some() && self.voice.view() == view
    }

    /// The view that remotes and the voice are for: that of the main screen.
    /// While it is away, whoever has another screen in front of him means that
    /// one.
    pub(super) fn led(&self) -> String {
        let online = |id: &str| self.screens.get(id).is_some_and(|seen| seen.online);
        let there = self.config.screens.iter().filter(|s| online(&s.id));
        let mut shown = there.map(|s| (s.id.as_str(), self.config.shown_on(&s.id)));
        if shown.clone().any(|(_, show)| show.is_empty()) {
            return SHARED.to_string();
        }
        shown.find(|(_, show)| *show == "own").map_or(SHARED, |(id, _)| id).to_string()
    }

    /// The view that something said is about: the one where the conversation
    /// is seen, unless that always shows the same page.
    pub(super) fn here(&self) -> String {
        let view = self.voice.view();
        let there = self.overlay.is_some() && !self.seen(view).is_fixed();
        if there { view.to_string() } else { self.led() }
    }
}

impl Core {
    pub(super) fn open_page(&self, view: &str, page: Page) {
        let (ask, age) = {
            let s = &mut *self.state.lock();
            let v = s.view(view);
            if !v.open(page) {
                return;
            }
            let (city, asset) = (v.city, v.asset);
            match page {
                Page::Assets => (s.symbol(asset).map(Ask::History), super::HISTORY_EVERY),
                Page::Weather => (s.config.cities.get(city).cloned().map(Ask::Weather), super::WEATHER_ENTRY),
                _ => (None, Duration::ZERO),
            }
        };
        if let Some(ask) = ask {
            self.want(ask, age);
        }
        if page == Page::Music {
            self.rescan();
            self.settle_cover(true);
        }
        self.wake.notify_one();
    }

    /// The coming days instead of the weather now, or the other way round.
    pub(super) fn turn_forecast(&self, view: &str, on: bool) {
        self.state.lock().view(view).forecast = on;
        self.touch();
    }

    /// Perform one of the actions keys, pages and voice share.
    pub async fn action(&self, view: &str, action: &str, from_voice: bool) -> Res<()> {
        if let Some(id) = action.strip_prefix(crate::remote::profiles::TOOL) {
            return self.run_endpoint(id);
        }
        if !crate::remote::profiles::is_action(action) {
            return input("未知操作。");
        }
        let (page, talking) = {
            let mut s = self.state.lock();
            let v = s.view(view);
            v.used = Instant::now();
            (v.page, s.talks_on(view))
        };
        let action = match action {
            // The other side of a page, and back.
            "menu" if page == Page::Music => "music_list",
            "menu" if page == Page::MusicList => "open_music",
            "menu" if matches!(page, Page::Weather | Page::Calendar) => "confirm",
            "menu" => "home",
            // Any key leaves the clock.
            "confirm" | "up" | "down" | "left" | "right" if page == Page::Clock => "home",
            other => other,
        };
        let anytime = action.starts_with("music_")
            || action.starts_with("volume_")
            || matches!(action, "mute" | "stop_talking" | "repeat_answer");
        if talking && !from_voice && !anytime {
            if matches!(action, "back" | "home" | "confirm") {
                self.stop_talking();
            }
            return Ok(());
        }
        match action {
            "open_assets" => self.open_page(view, Page::Assets),
            "open_weather" => self.open_page(view, Page::Weather),
            "open_music" => self.open_page(view, Page::Music),
            "open_clock" => self.open_page(view, Page::Clock),
            "open_calendar" => self.open_page(view, Page::Calendar),
            "music_list" => self.open_list(view),
            "music_source" => self.turn_shelf(view, true),
            "music_toggle" => self.toggle_music(view).await?,
            "music_random" => {
                let result = self.surprise("auto", view).await;
                self.state.lock().search_message = result.unwrap_or_else(|e| e.to_string());
            }
            "music_pause" => drop(self.player.command(MusicAction::Pause, "").await?),
            "music_resume" if self.player.is_idle() => self.toggle_music(view).await?,
            "music_resume" => drop(self.player.command(MusicAction::Resume, "").await?),
            "music_next" => drop(self.next_by_key(view).await?),
            "music_previous" => drop(self.player.command(MusicAction::Previous, "").await?),
            "music_forward" => self.jump(JUMP, None).await?,
            "music_rewind" => self.jump(-JUMP, None).await?,
            "music_stop" => {
                self.cancel_search();
                self.player.command(MusicAction::Stop, "").await?;
            }
            "volume_up" => drop(self.change_volume(VolumeKey::Up, from_voice).await),
            "volume_down" => drop(self.change_volume(VolumeKey::Down, from_voice).await),
            "mute" => drop(self.change_volume(VolumeKey::Mute, from_voice).await),
            "none" => return Ok(()),
            "stop_talking" => self.stop_talking(),
            "repeat_answer" => self.repeat_answer()?,
            "home" => self.state.lock().view(view).home(),
            "back" => {
                let mut s = self.state.lock();
                let v = s.view(view);
                if v.page == Page::MusicList {
                    v.page = Page::Music;
                } else if v.forecast {
                    v.forecast = false;
                } else if v.behind {
                    v.open(Page::More);
                } else {
                    v.home();
                }
            }
            _ => self.move_or_confirm(view, page, action).await?,
        }
        self.settle_cover(false);
        self.touch();
        Ok(())
    }

    /// What the arrows and the confirm key do on a page.
    async fn move_or_confirm(&self, view: &str, page: Page, action: &str) -> Res<()> {
        let forward = matches!(action, "right" | "down");
        let confirm = action == "confirm";
        let sideways = matches!(action, "left" | "right");
        match page {
            Page::Home | Page::More if confirm => self.choose_card(view, page)?,
            Page::Home | Page::More => self.move_to_card(view, page, action),
            Page::Calendar => {
                let mut s = self.state.lock();
                let v = s.view(view);
                // Nobody needs another century.
                let by = if forward { 1 } else { -1 };
                v.month = if confirm { 0 } else { (v.month + by).clamp(-600, 600) };
            }
            Page::Weather if confirm => {
                let mut s = self.state.lock();
                let v = s.view(view);
                v.forecast = !v.forecast;
            }
            Page::Weather | Page::Assets if !confirm => self.turn_over(view, page, forward),
            Page::Music if confirm => self.toggle_music(view).await?,
            Page::Music if sideways => {
                if forward {
                    self.next_by_key(view).await?;
                } else {
                    self.player.command(MusicAction::Previous, "").await?;
                }
            }
            Page::Music => self.jump(if forward { -JUMP } else { JUMP }, None).await?,
            Page::MusicList if confirm => self.play_selected(view).await?,
            Page::MusicList if sideways => self.turn_shelf(view, forward),
            Page::MusicList => {
                let count = self.list_length();
                let mut s = self.state.lock();
                s.list_message.clear();
                let v = s.view(view);
                if count > 0 {
                    let song = v.song.min(count - 1);
                    v.song = if forward { (song + 1).min(count - 1) } else { song.saturating_sub(1) };
                }
            }
            Page::Clock | Page::Weather | Page::Assets => {}
        }
        Ok(())
    }

    /// Open what is behind the selected card.
    fn choose_card(&self, view: &str, page: Page) -> Res<()> {
        let behind = {
            let s = &mut *self.state.lock();
            let v = s.view(view);
            let index = if page == Page::More { v.more } else { v.focus };
            s.behind(page, index)
        };
        match behind {
            Behind::Interface(id) => self.run_endpoint(&id)?,
            Behind::Page(next) => {
                self.open_page(view, next);
                self.state.lock().view(view).behind = page == Page::More;
            }
        }
        Ok(())
    }

    /// Select another card.
    fn move_to_card(&self, view: &str, page: Page, action: &str) {
        let s = &mut *self.state.lock();
        let count = if page == Page::More { s.split_cards().1.len() } else { s.places() };
        let last = count.saturating_sub(1);
        let visible = !s.config.remotes.is_empty();
        // A NOTE4 has all cards below each other.
        let main = s.config.main_screen().map_or("", |screen| &screen.id);
        let lines = s.config.note(if view == SHARED { main } else { view }).is_some();
        let v = s.view(view);
        // The first press only shows what is selected.
        if !visible && !std::mem::replace(&mut v.keyed, true) {
            return;
        }
        let focus = if page == Page::More { &mut v.more } else { &mut v.focus };
        let cards = if page == Page::More { more_cards(count) } else { home_cards(count) };
        let at = (*focus).min(last);
        let beside = card_towards(&cards, at, action).filter(|_| !lines);
        // All of them can be reached with two keys, too.
        let next = if matches!(action, "right" | "down") { at + 1 } else { at.saturating_sub(1) };
        *focus = beside.unwrap_or(next).min(last);
    }

    /// The next city or price.
    fn turn_over(&self, view: &str, page: Page, forward: bool) {
        {
            let s = &mut *self.state.lock();
            let (cities, prices) = (s.config.cities.len(), s.quotes.len());
            let v = s.view(view);
            let (at, count) = if page == Page::Weather { (&mut v.city, cities) } else { (&mut v.asset, prices) };
            if count > 0 {
                *at = turn((*at).min(count - 1), count, forward);
            }
        }
        self.open_page(view, page);
    }

    /// Go forward or back in the song, and show where.
    pub async fn jump(&self, by: f64, to: Option<f64>) -> Res<()> {
        if self.player.is_idle() {
            return Ok(());
        }
        let now = self.player.snapshot();
        let place = if now.trial { None } else { self.player.seek(by, to).await? };
        let problem = match place {
            Some(_) => "",
            None if now.trial => "试听片段不能快进或后退",
            None => "正在直播，不能快进或后退",
        };
        let (position, duration) = place.unwrap_or_default();
        let shown = Jump { forward: to.map_or(by > 0.0, |to| to > now.position), position, duration, problem };
        {
            let mut s = self.state.lock();
            s.volume = None;
            s.jump = Some((shown, Instant::now() + super::devices::VOLUME_SHOWN));
        }
        self.touch();
        self.wake.notify_one();
        Ok(())
    }

    /// A touch at panel coordinates.
    pub async fn on_touch(&self, view: &str, x: i32, y: i32) -> Res<()> {
        if !(0..960).contains(&x) || !(0..540).contains(&y) {
            return input("坐标越界");
        }
        let (page, busy, others, places) = {
            let s = &mut *self.state.lock();
            let v = s.view(view);
            v.used = Instant::now();
            let page = v.page;
            let others = if page == Page::Weather { s.config.cities.len() } else { s.quotes.len() };
            let places = if page == Page::More { s.split_cards().1.len() } else { s.places() };
            (page, s.talks_on(view), others, places)
        };
        // A touch ends an answer that is being spoken.
        if busy {
            self.stop_talking();
            return Ok(());
        }
        let hit = |areas: &[Rect]| touched(areas, (x, y));
        let action = match page {
            Page::Clock => Some("confirm"),
            _ if page != Page::Home && BACK.contains(x, y) => Some("back"),
            _ if TIME.contains(x, y) => Some("open_clock"),
            Page::Home => {
                let cards = home_cards(places);
                hit(&cards).map(|card| self.touch_card(view, card, cards[card], (x, y)))
            }
            Page::More => hit(&more_cards(places)).map(|card| {
                self.state.lock().view(view).more = card;
                "confirm"
            }),
            Page::Calendar => hit(&BAR).map(|button| ["left", "confirm", "right"][button]),
            // A touch beside the buttons does nothing, so that nobody turns
            // over by mistake. Two are the same in both directions.
            Page::Weather | Page::Assets => match hit(&BAR) {
                Some(0) if others > 2 => Some("left"),
                Some(1) if page == Page::Weather => Some("confirm"),
                Some(2) if others > 1 => Some("right"),
                _ => None,
            },
            Page::Music | Page::MusicList if MENU.contains(x, y) => Some("menu"),
            Page::Music => match hit(&PLAYBACK) {
                Some(button) => Some(PLAYBACK_KEYS[button]),
                None if MUSIC_COVER.contains(x, y) => Some("music_toggle"),
                // The name of the song leads to the others.
                None => (x > MUSIC_COVER.x1 && y < SONG_NAME).then_some("music_list"),
            },
            Page::MusicList => self.touch_list(view, (x, y)),
        };
        let Some(action) = action else { return Ok(()) };
        let done = self.press(view, action).await;
        self.state.lock().view(view).stays = false;
        done
    }

    /// Select a card, and tell which key does the same as the touch. A large
    /// card with a song has buttons of its own.
    fn touch_card(&self, view: &str, card: usize, area: Rect, at: (i32, i32)) -> &'static str {
        let mut s = self.state.lock();
        let song = matches!(s.behind(Page::Home, card), Behind::Page(Page::Music));
        let button = song_buttons(area).filter(|_| song).and_then(|buttons| touched(&buttons, at));
        let v = s.view(view);
        (v.focus, v.stays) = (card, button.is_some());
        button.map_or("confirm", |button| ["music_previous", "music_toggle", "music_next"][button])
    }

    /// The same for the list of songs, where some touches do what no key does.
    fn touch_list(&self, view: &str, at: (i32, i32)) -> Option<&'static str> {
        let count = self.list_length();
        let tabs = list_tabs(self.state.lock().shelves().len());
        if let Some(tab) = touched(&tabs, at) {
            self.pick_shelf(view, tab);
        } else if let Some(button @ (0 | 2)) = touched(&BAR, at).filter(|_| count > LIST_ROWS) {
            self.turn_list(view, button == 2);
            self.touch();
        } else if let Some(row) = touched(&std::array::from_fn::<_, LIST_ROWS, _>(list_row), at) {
            let mut s = self.state.lock();
            let v = s.view(view);
            let index = scene::window(v.song.min(count.saturating_sub(1)), count, LIST_ROWS) + row;
            if index < count {
                v.song = index;
                return Some("confirm");
            }
        }
        None
    }

    // ----------------------------------------------------------- picture

    /// For how many seconds nobody did anything with this screen.
    pub fn idle(&self, screen: &str) -> u64 {
        let view = self.view_of(screen);
        let s = self.state.lock();
        let v = s.seen(&view);
        if s.talks_on(&view) { 0 } else { v.used.elapsed().as_secs() }
    }

    /// Draw what a screen shows now. Returns the name of its picture and the
    /// version. Without a screen it is the view that most of them share.
    pub async fn show(&self, screen: &str) -> (String, u64) {
        let start = screen == START;
        let view = if start { START.to_string() } else { self.view_of(screen) };
        let panel = self.panel(screen);
        let (mut frame, cover) = self.compose(&view, panel);
        if let Some((source, area)) = cover {
            let picture = self.covers.get(&source, area.width(), area.height()).await;
            let found = scene::Cover(picture);
            match &mut frame.scene {
                Scene::Music(music) => music.cover = found,
                Scene::Home(home) => {
                    for card in &mut home.cards {
                        if let Card::Music { cover, .. } = card {
                            *cover = found.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        // Screens that show the same differ in their size and charge.
        let mut name = if panel == Panel::Note { format!("{view}\n400x300") } else { view.clone() };
        if matches!(frame.scene, Scene::Home(_) | Scene::Clock(_))
            && let Some((owner, level)) = self.charge(if start { SHARED } else { &view }, screen)
        {
            frame.battery = Some(level);
            name = format!("{name}\n{owner}");
        }
        let version = self.frames.update(&name, frame);
        (name, version)
    }

    fn compose(&self, view: &str, panel: Panel) -> (Frame, Option<(covers::Source, Rect)>) {
        let start = View { fixed: true, ..View::new("own") };
        let note = panel == Panel::Note;
        let mut music = self.player.snapshot();
        let ahead = if note { self.player.lines_ahead(NOTE_AHEAD) } else { None };
        let library = self.player.library.tracks();
        let folder = self.player.library.has_folder();
        let s = &mut *self.state.lock();
        if note {
            let v = s.view(view);
            v.verse = verse(&v.verse, ahead.as_ref().unwrap_or(&music.lines));
            music.lines = v.verse.iter().map(|line| (line.clone(), false)).collect();
        }
        let s = &*s;
        let v = if view == START { &start } else { s.seen(view) };
        let mut cover = None;
        let cities = &s.config.cities;
        let weather = |index: usize| weather::scene(cities, index.min(cities.len() - 1), &s.weathers);
        // Without keys there is nothing to choose with.
        let choosing = !s.config.remotes.is_empty() || v.keyed || note;
        let overlay = s.overlay.as_ref().filter(|_| view != START && s.talks_on(view));
        let scene = if let Some(o) = overlay {
            Scene::Talk(scene::Talk { title: o.title, user: o.user.clone(), reply: o.reply.clone() })
        } else {
            match v.page {
                Page::Home => {
                    let song = s.split_cards().0.iter().position(|tile| tile.kind == "music");
                    let place = song.and_then(|index| panel.card_cover(s.places(), index));
                    cover = playing_cover(v, &music).zip(place);
                    let focus = choosing.then_some(v.focus);
                    Scene::Home(s.home_scene(focus, &self.queries, &music, library.len()))
                }
                Page::More => {
                    let focus = choosing.then_some(v.more);
                    Scene::More(s.more_scene(focus, &self.queries, &music, library.len()))
                }
                Page::Calendar => Scene::Calendar(scene::Month::away(v.month)),
                Page::Clock => Scene::Clock(scene::ClockPage {
                    weather: Some(weather(0)).filter(|w| w.temp.is_some()),
                    music: if music.playing { music::spoken_name(&music) } else { String::new() },
                }),
                Page::Weather if v.forecast => {
                    Scene::Forecast(weather::forecast(cities, v.city.min(cities.len() - 1), &s.weathers))
                }
                Page::Weather => Scene::Weather(weather(v.city)),
                Page::Assets => Scene::Assets(quotes::scene(&s.quotes, v.asset, &s.quote_error, &s.histories)),
                Page::Music => {
                    cover = playing_cover(v, &music).map(|c| (c, panel.song_cover()));
                    let idle = music.title.is_empty();
                    Scene::Music(if idle {
                        music::idle_scene(&music, s.shelf(&library), library.len(), note)
                    } else {
                        music::playing_scene(&music)
                    })
                }
                Page::MusicList => Scene::List(s.list_scene(v, &library, folder, panel)),
            }
        };
        let volume = s.volume.map(|(v, _)| v).filter(|_| !v.is_fixed() || v.page == Page::Music);
        let jump = s.jump.map(|(j, _)| j).filter(|_| matches!(scene, Scene::Music(_)));
        (Frame { panel, clock: Clock::now(), scene, volume, jump, menu: Self::menu_key(s), battery: None }, cover)
    }
}

/// Three lines of a song. They stay while one of them is sung, because a new
/// picture for every line would be too much for a slow panel.
fn verse(shown: &[String], lines: &[(String, bool)]) -> Vec<String> {
    // While nobody sings it is the line before, or the first one.
    let current = lines.iter().position(|(_, current)| *current).unwrap_or(0);
    if lines.get(current).is_some_and(|(line, _)| shown.contains(line)) {
        return shown.to_vec();
    }
    let coming = lines.iter().skip(current).map(|(line, _)| line).filter(|line| !line.is_empty());
    coming.take(3).cloned().collect()
}

fn playing_cover(v: &View, music: &Snapshot) -> Option<covers::Source> {
    v.now_cover.clone().filter(|_| !music.title.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_screen_stays_on_its_page() {
        let mut v = View::new("music");
        assert!(v.is_fixed() && v.page == Page::Music);
        assert!(!v.open(Page::Weather) && v.open(Page::MusicList));
        v.home();
        assert_eq!(v.page, Page::Music);
        let mut v = View::new("own");
        assert!(!v.is_fixed() && v.open(Page::Weather));
        v.home();
        assert_eq!(v.page, Page::Home);
    }

    #[test]
    fn only_visible_data_is_fetched() {
        let cards = ["weather", "music"];
        assert_eq!(View::new("").needs(&cards), (false, true));
        assert_eq!(View::new("").needs(&["assets"]), (true, false));
        assert_eq!(View::new("assets").needs(&cards), (true, false));
        assert_eq!(View::new("clock").needs(&cards), (false, true));
        assert_eq!(View::new("music").needs(&cards), (false, false));
    }

    #[test]
    fn a_verse_stays_until_it_was_sung() {
        let song = ["一", "二", "三", "四", "五"];
        let at = |i: usize| -> Vec<(String, bool)> {
            (i.saturating_sub(1)..song.len()).take(4).map(|k| (song[k].to_string(), k == i)).collect()
        };
        let mut shown =
            verse(&[], &[("一".into(), false), ("二".into(), false), ("三".into(), false), ("四".into(), false)]);
        assert_eq!(shown, ["一", "二", "三"], "before the first line");
        for (i, first) in [(0, "一"), (1, "一"), (2, "一"), (3, "四"), (4, "四")] {
            shown = verse(&shown, &at(i));
            assert_eq!(shown[0], first, "{i}");
        }
        // An empty line between two parts of the song.
        let pause = [("五", false), ("", false), ("六", false), ("七", false)].map(|(line, on)| (line.to_string(), on));
        assert_eq!(verse(&shown, &pause), shown);
        assert_eq!(verse(&[], &pause), ["五", "六", "七"]);
        assert_eq!(verse(&shown, &at(1))[0], "二", "somebody went back");
        assert!(verse(&shown, &[]).is_empty());
    }

    #[test]
    fn turning_wraps_around() {
        assert_eq!([turn(0, 3, false), turn(2, 3, true), turn(1, 3, true)], [2, 0, 2]);
    }
}
