//! What each screen shows, and what keys and touches do there.
//!
//! Screens that follow each other share one view, which the remote and the
//! control page move as well. A screen with its own or a fixed page has a view
//! of its own.

use std::time::{Duration, Instant};

use serde::Serialize;

use super::{Ask, Core, State, music};
use crate::audio::VolumeKey;
use crate::config::SHOWS;
use crate::covers;
use crate::intents::MusicAction;
use crate::music::player::Snapshot;
use crate::render::canvas::Rect;
use crate::render::pages::{
    BACK, CITY_ARROWS, LIST_COVER, LIST_PAGES, LIST_ROWS, MENU, MUSIC_COVER, PLAYBACK, SOURCE, TIME, TURN, card_cover,
    home_cards, list_row, list_tabs,
};
use crate::render::scene::{self, Card, CardBody, Clock, Frame, Jump, Scene};
use crate::util::{Res, input};
use crate::{quotes, weather};

/// Name of the view that follows the remote and the control page.
pub const SHARED: &str = "";

/// Seconds one press goes forward or back in a song.
const JUMP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Home,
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
    /// Somebody used keys, so the selection has to be visible.
    keyed: bool,
    pub(super) city: usize,
    /// The coming days instead of the weather now.
    forecast: bool,
    pub(super) asset: usize,
    /// Selected row of the song list, and the row whose cover is shown.
    pub(super) song: usize,
    pub(super) song_cover: usize,
    pub(super) song_cover_due: Option<Instant>,
    /// Cover on the playback page and when the next one replaces it.
    pub(super) now_cover: Option<covers::Source>,
    pub(super) now_cover_due: Option<Instant>,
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
            keyed: false,
            city: 0,
            forecast: false,
            asset: 0,
            song: 0,
            song_cover: 0,
            song_cover_due: None,
            now_cover: None,
            now_cover_due: None,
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
        }
        self.page = page;
        true
    }

    pub(super) fn home(&mut self) {
        self.open(self.base);
    }

    /// Whether the page shows prices or the weather of some city.
    pub(super) fn needs(&self, cards: &[&str]) -> (bool, bool) {
        let card = |name: &str| self.page == Page::Home && cards.contains(&name);
        let quotes = self.page == Page::Assets || card("assets");
        let weather = matches!(self.page, Page::Weather | Page::Clock) || card("weather");
        (quotes, weather)
    }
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
            (v.page, !v.is_fixed() && s.overlay.is_some())
        };
        let action = match action {
            // The other side of a page, and back.
            "menu" if page == Page::Music => "music_list",
            "menu" if page == Page::MusicList => "open_music",
            "menu" if page == Page::Weather => "confirm",
            "menu" => "home",
            "tv" if matches!(page, Page::Music | Page::MusicList) => "music_source",
            "tv" => "open_clock",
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
            "music_list" => self.open_list(view),
            "music_source" => self.turn_shelf(view, true),
            "music_toggle" => self.toggle_music().await?,
            "music_random" => {
                let result = self.surprise("auto").await;
                self.state.lock().search_message = result.unwrap_or_else(|e| e.to_string());
            }
            "music_pause" => drop(self.player.command(MusicAction::Pause, "").await?),
            "music_resume" if self.player.is_idle() => self.toggle_music().await?,
            "music_resume" => drop(self.player.command(MusicAction::Resume, "").await?),
            "music_next" => drop(self.player.command(MusicAction::Next, "").await?),
            "music_previous" => drop(self.player.command(MusicAction::Previous, "").await?),
            "music_forward" => self.jump(JUMP, None).await?,
            "music_rewind" => self.jump(-JUMP, None).await?,
            "music_stop" => {
                self.cancel_search();
                self.player.command(MusicAction::Stop, "").await?;
            }
            "volume_up" => self.change_volume(VolumeKey::Up).await,
            "volume_down" => self.change_volume(VolumeKey::Down).await,
            "mute" => self.change_volume(VolumeKey::Mute).await,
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

    async fn move_or_confirm(&self, view: &str, page: Page, action: &str) -> Res<()> {
        let forward = matches!(action, "right" | "down");
        let confirm = action == "confirm";
        let sideways = matches!(action, "left" | "right");
        match page {
            Page::Music if !sideways && !confirm => self.jump(if forward { -JUMP } else { JUMP }, None).await?,
            Page::Home if confirm => {
                let kind = {
                    let s = &mut *self.state.lock();
                    let focus = s.view(view).focus.min(s.config.home.len() - 1);
                    s.config.home[focus].kind.clone()
                };
                self.open_page(view, Page::named(&kind));
            }
            Page::Home => {
                let s = &mut *self.state.lock();
                let last = s.config.home.len() - 1;
                let visible = !s.config.remotes.is_empty();
                let v = s.view(view);
                // The first press only shows what is selected.
                if !visible && !std::mem::replace(&mut v.keyed, true) {
                    return Ok(());
                }
                v.focus = if forward { (v.focus + 1).min(last) } else { v.focus.saturating_sub(1) };
            }
            Page::Weather if confirm => {
                let mut s = self.state.lock();
                let v = s.view(view);
                v.forecast = !v.forecast;
            }
            Page::Weather => {
                {
                    let s = &mut *self.state.lock();
                    let count = s.config.cities.len();
                    let v = s.view(view);
                    v.city = turn(v.city.min(count - 1), count, forward);
                }
                self.open_page(view, Page::Weather);
            }
            Page::Assets if !confirm => {
                {
                    let s = &mut *self.state.lock();
                    let count = s.quotes.len();
                    let v = s.view(view);
                    if count > 0 {
                        v.asset = turn(v.asset.min(count - 1), count, forward);
                    }
                }
                self.open_page(view, Page::Assets);
            }
            Page::Music if sideways => {
                let action = if forward { MusicAction::Next } else { MusicAction::Previous };
                self.player.command(action, "").await?;
            }
            Page::Music if confirm => self.toggle_music().await?,
            Page::MusicList if sideways => self.turn_shelf(view, forward),
            Page::MusicList if confirm => self.play_selected(view).await?,
            Page::MusicList => {
                let count = self.list_length();
                let mut s = self.state.lock();
                s.list_message.clear();
                let v = s.view(view);
                if count > 0 {
                    let song = v.song.min(count - 1);
                    v.song = if forward { (song + 1).min(count - 1) } else { song.saturating_sub(1) };
                    v.song_cover_due = Some(Instant::now() + super::COVER_DELAY);
                    drop(s);
                    self.wake.notify_one();
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The wheel of some screens has only two directions. Beside a song they
    /// are for the volume, because such a screen may have no remote.
    pub async fn on_wheel(&self, view: &str, key: &str) -> Res<()> {
        let playing = self.state.lock().seen(view).page == Page::Music;
        let action = match key {
            "up" if playing => "volume_up",
            "down" if playing => "volume_down",
            other => other,
        };
        self.press(view, action).await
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
        let (page, busy, arrows, cards) = {
            let s = &mut *self.state.lock();
            let v = s.view(view);
            v.used = Instant::now();
            let (page, follows, now) = (v.page, !v.is_fixed(), !v.forecast);
            (page, follows && s.overlay.is_some(), now && s.config.cities.len() > 1, s.config.home.len())
        };
        // A touch ends an answer that is being spoken.
        if busy {
            self.stop_talking();
            return Ok(());
        }
        let hit = |areas: &[Rect]| areas.iter().position(|area| area.contains(x, y));
        let action = match page {
            Page::Clock => "confirm",
            _ if page != Page::Home && BACK.contains(x, y) => "back",
            _ if TIME.contains(x, y) => "open_clock",
            Page::Home => match hit(&home_cards(cards)) {
                Some(card) => {
                    self.state.lock().view(view).focus = card;
                    "confirm"
                }
                None => return Ok(()),
            },
            Page::Weather => match hit(&CITY_ARROWS).filter(|_| arrows) {
                Some(0) => "left",
                Some(_) => "right",
                // The button in the corner, and everything else as well.
                None => "confirm",
            },
            // Prices are turned like pages, or with the arrows above.
            Page::Assets if y < 80 && x < TURN.x0 - 20 => return Ok(()),
            Page::Assets if x < if y < 80 { (TURN.x0 + TURN.x1) / 2 } else { 480 } => "left",
            Page::Assets => "right",
            Page::Music if SOURCE.contains(x, y) => "music_source",
            Page::Music => match hit(&PLAYBACK) {
                Some(button) => {
                    const BAR: [&str; 7] = [
                        "volume_down",
                        "music_previous",
                        "music_rewind",
                        "music_toggle",
                        "music_forward",
                        "music_next",
                        "volume_up",
                    ];
                    BAR[button]
                }
                // The name of the song leads to the others.
                None if y < 80 || (y < 436 && x < 270) => "music_list",
                None if y < 436 => "music_toggle",
                None => return Ok(()),
            },
            Page::MusicList if MENU.contains(x, y) => "menu",
            Page::MusicList if SOURCE.contains(x, y) => "music_source",
            Page::MusicList if LIST_COVER.contains(x, y) => "confirm",
            Page::MusicList => {
                let count = self.list_length();
                let tabs = list_tabs(self.state.lock().shelves().len());
                if let Some(tab) = hit(&tabs) {
                    self.pick_shelf(view, tab);
                } else if let Some(page) = hit(&LIST_PAGES).filter(|_| count > LIST_ROWS) {
                    self.turn_list(view, page == 1);
                    self.touch();
                } else if let Some(row) = hit(&std::array::from_fn::<_, LIST_ROWS, _>(list_row)) {
                    {
                        let mut s = self.state.lock();
                        let v = s.view(view);
                        let index = scene::window(v.song.min(count.saturating_sub(1)), count, LIST_ROWS) + row;
                        if index >= count {
                            return Ok(());
                        }
                        v.song = index;
                    }
                    return self.press(view, "confirm").await;
                }
                return Ok(());
            }
        };
        self.press(view, action).await
    }

    // ----------------------------------------------------------- picture

    /// For how many seconds nobody did anything with this screen.
    pub fn idle(&self, screen: &str) -> u64 {
        let view = self.view_of(screen);
        let s = self.state.lock();
        let v = s.seen(&view);
        if s.overlay.is_some() && !v.is_fixed() { 0 } else { v.used.elapsed().as_secs() }
    }

    /// Draw what a screen shows now. Returns the name of its picture and the
    /// version. Without a screen it is the view that most of them share.
    pub async fn show(&self, screen: &str) -> (String, u64) {
        let start = screen == START;
        let view = if start { START.to_string() } else { self.view_of(screen) };
        let (mut frame, cover) = self.compose(&view);
        if let Some((source, area)) = cover {
            let picture = self.covers.get(&source, area.width(), area.height()).await;
            let found = scene::Cover(picture);
            match &mut frame.scene {
                Scene::Music(music) => music.cover = found,
                Scene::List(list) => list.cover = found,
                Scene::Home(home) => {
                    for card in &mut home.cards {
                        if let CardBody::Music { cover, .. } = &mut card.body {
                            *cover = found.clone();
                        }
                    }
                }
                _ => {}
            }
        }
        // Screens that show the same differ in their charge.
        let mut name = view;
        if matches!(frame.scene, Scene::Home(_))
            && let Some((owner, level)) = self.charge(if start { SHARED } else { &name }, screen)
        {
            frame.battery = Some(level);
            name = format!("{name}\n{owner}");
        }
        let version = self.frames.update(&name, frame);
        (name, version)
    }

    fn compose(&self, view: &str) -> (Frame, Option<(covers::Source, Rect)>) {
        let start = View { fixed: true, ..View::new("own") };
        let music = self.player.snapshot();
        let library = self.player.library.tracks();
        let folder = self.player.library.has_folder();
        let s = &*self.state.lock();
        let v = if view == START { &start } else { s.seen(view) };
        let mut cover = None;
        let weather = |index: usize| {
            let city = &s.config.cities[index.min(s.config.cities.len() - 1)];
            weather::scene(city, s.config.cities.len() > 1, s.weathers.get(city))
        };
        let overlay = s.overlay.as_ref().filter(|_| !v.is_fixed());
        let scene = if let Some(o) = overlay {
            Scene::Talk(scene::Talk { title: o.title, user: o.user.clone(), reply: o.reply.clone() })
        } else {
            match v.page {
                Page::Home => {
                    let areas = home_cards(s.config.home.len());
                    let cards = s.config.home.iter().zip(&areas).map(|(tile, area)| {
                        let body = match tile.kind.as_str() {
                            "weather" => CardBody::Weather(weather(0)),
                            "assets" => CardBody::Assets(s.quotes.iter().take(4).map(quotes::row).collect()),
                            _ => {
                                cover = playing_cover(v, &music).map(|c| (c, card_cover(*area)));
                                music_card(&music, library.len())
                            }
                        };
                        Card { name: tile.name.clone(), body }
                    });
                    let cards = cards.collect();
                    // Without keys there is nothing to choose with.
                    let choosing = !s.config.remotes.is_empty() || v.keyed;
                    let focus = choosing.then_some(v.focus.min(s.config.home.len() - 1));
                    Scene::Home(scene::Home { focus, cards })
                }
                Page::Clock => Scene::Clock(scene::ClockPage {
                    weather: Some(weather(0)).filter(|w| w.temp.is_some()),
                    music: if music.playing { music::spoken_name(&music) } else { String::new() },
                }),
                Page::Weather if v.forecast => {
                    let city = &s.config.cities[v.city.min(s.config.cities.len() - 1)];
                    Scene::Forecast(weather::forecast(city, s.config.cities.len() > 1, s.weathers.get(city)))
                }
                Page::Weather => Scene::Weather(weather(v.city)),
                Page::Assets => Scene::Assets(quotes::scene(&s.quotes, v.asset, &s.quote_error, &s.histories)),
                Page::Music => {
                    cover = playing_cover(v, &music).map(|c| (c, MUSIC_COVER));
                    let idle = music.title.is_empty();
                    Scene::Music(if idle {
                        music::idle_scene(&music, s.shelf(&library), library.len())
                    } else {
                        music::playing_scene(&music)
                    })
                }
                Page::MusicList => {
                    cover = s.list_cover(v, &library, &self.cover_files).map(|c| (c, LIST_COVER));
                    Scene::List(s.list_scene(v, &library, folder))
                }
            }
        };
        let volume = s.volume.map(|(v, _)| v).filter(|_| !v.is_fixed());
        let jump = s.jump.map(|(j, _)| j).filter(|_| matches!(scene, Scene::Music(_)));
        (Frame { clock: Clock::now(), scene, volume, jump, keys: Self::keys(s), battery: None }, cover)
    }
}

fn playing_cover(v: &View, music: &Snapshot) -> Option<covers::Source> {
    v.now_cover.clone().filter(|_| !music.title.is_empty())
}

fn music_card(music: &Snapshot, songs: usize) -> CardBody {
    if music.title.is_empty() {
        let artist = if songs > 0 { format!("本地 {songs} 首") } else { String::new() };
        return CardBody::Music { title: "未播放".into(), artist, status: String::new(), cover: scene::Cover(None) };
    }
    CardBody::Music {
        title: music.title.clone(),
        artist: music.artist.clone(),
        status: if music.playing { "正在播放" } else { "已暂停" }.into(),
        cover: scene::Cover(None),
    }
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
    fn turning_wraps_around() {
        assert_eq!([turn(0, 3, false), turn(2, 3, true), turn(1, 3, true)], [2, 0, 2]);
    }
}
