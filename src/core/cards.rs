//! The cards of the start page: what they show, and what is behind them.

use std::time::Duration;

use serde_json::{Map, Value, json};

use super::pages::{Page, View};
use super::{Ask, Core, State};
use crate::config::Tile;
use crate::music::player::Snapshot;
use crate::queries::{Queries, Query};
use crate::remote::profiles::TOOL;
use crate::render::home::{PLACES, home_cards};
use crate::render::scene::{self, Card, Month};
use crate::util::Res;
use crate::{quotes, weather};

/// How old a value of an own interface may get while somebody can see it.
const FACTS_EVERY: Duration = Duration::from_secs(300);
/// One that could not be read is tried again sooner.
const FACTS_AGAIN: Duration = Duration::from_secs(60);

/// What one of the user's own interfaces said last.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fact {
    value: String,
    /// The time of day it was read.
    at: String,
    failed: bool,
}

/// What a card does when it is chosen.
pub(super) enum Behind {
    Page(Page),
    /// Asks one of the user's own interfaces and tells the answer.
    Interface(String),
}

fn interface(tile: &Tile) -> Option<&str> {
    tile.kind.strip_prefix(TOOL)
}

fn name(tile: &Tile, queries: &Queries) -> String {
    match interface(tile) {
        Some(id) => queries.find(id).map_or_else(|| "接口".into(), |q| q.name),
        None => crate::config::tile_name(&tile.kind).into(),
    }
}

impl State {
    /// The cards on the start page, and those that have no room there.
    pub(super) fn split_cards(&self) -> (&[Tile], &[Tile]) {
        let home = self.config.home.as_slice();
        if home.len() > PLACES { home.split_at(PLACES - 1) } else { (home, &[]) }
    }

    /// How many can be chosen on the start page.
    pub(super) fn places(&self) -> usize {
        let (here, rest) = self.split_cards();
        here.len() + usize::from(!rest.is_empty())
    }

    /// What is behind a card of the start page, or of the page with the others.
    pub(super) fn behind(&self, page: Page, index: usize) -> Behind {
        let (here, rest) = self.split_cards();
        let tiles = if page == Page::More { rest } else { here };
        match tiles.get(index) {
            Some(tile) => match interface(tile) {
                Some(id) => Behind::Interface(id.to_string()),
                None => Behind::Page(Page::named(&tile.kind)),
            },
            None if page == Page::Home && !rest.is_empty() => Behind::Page(Page::More),
            None => Behind::Page(Page::Home),
        }
    }

    /// Interfaces whose values can be seen now, and how old those may be.
    pub(super) fn wanted_facts<'a>(
        &'a self, mut views: impl Iterator<Item = &'a View>, viewers: bool,
    ) -> impl Iterator<Item = (Ask, Duration)> + 'a {
        let seen = viewers || views.any(|v| matches!(v.page, Page::Home | Page::More));
        self.config.home.iter().filter(move |_| seen).filter_map(interface).map(|id| {
            let failed = self.facts.get(id).is_some_and(|fact| fact.failed);
            (Ask::Fact(id.to_string()), if failed { FACTS_AGAIN } else { FACTS_EVERY })
        })
    }

    /// Where the cards are on the picture of the start page, for the control
    /// page, which lets the user take hold of them.
    pub(super) fn places_state(&self) -> Value {
        json!(home_cards(self.places()).iter().map(|r| [r.x0, r.y0, r.x1, r.y1]).collect::<Vec<_>>())
    }

    /// The values as the control page shows them.
    pub(super) fn facts_state(&self) -> Value {
        let fact = |(id, fact): (&String, &Fact)| {
            (id.clone(), json!({"value": fact.value, "at": fact.at, "failed": fact.failed}))
        };
        Value::Object(self.facts.iter().map(fact).collect())
    }

    fn card(&self, tile: &Tile, queries: &Queries, music: &Snapshot, songs: usize) -> Card {
        match tile.kind.as_str() {
            "weather" => Card::Weather(weather::scene(&self.config.cities, 0, &self.weathers)),
            "assets" => Card::Assets(self.quotes.iter().take(6).map(quotes::row).collect()),
            "music" => music_card(music, songs),
            "calendar" => Card::Calendar(Month::away(0)),
            _ => {
                let fact = interface(tile).and_then(|id| self.facts.get(id)).cloned().unwrap_or_default();
                let at = match fact.at.as_str() {
                    "" if fact.failed => "连接不上".to_string(),
                    "" => "正在读取".to_string(),
                    at if fact.failed => format!("上次更新 {at}"),
                    at => format!("{at} 更新"),
                };
                let value = if fact.value.is_empty() { "--".into() } else { fact.value };
                Card::Fact { name: name(tile, queries), value, at }
            }
        }
    }

    pub(super) fn home_scene(
        &self, focus: Option<usize>, queries: &Queries, music: &Snapshot, songs: usize,
    ) -> scene::Home {
        let (here, rest) = self.split_cards();
        let mut cards: Vec<Card> = here.iter().map(|tile| self.card(tile, queries, music, songs)).collect();
        if !rest.is_empty() {
            cards.push(Card::More(rest.iter().map(|tile| name(tile, queries)).collect()));
        }
        scene::Home { focus: focus.map(|i| i.min(cards.len() - 1)), cards }
    }

    pub(super) fn more_scene(
        &self, focus: Option<usize>, queries: &Queries, music: &Snapshot, songs: usize,
    ) -> scene::Home {
        let (_, rest) = self.split_cards();
        let cards: Vec<Card> = rest.iter().map(|tile| self.card(tile, queries, music, songs)).collect();
        scene::Home { focus: focus.map(|i| i.min(cards.len().saturating_sub(1))), cards }
    }
}

impl Core {
    pub(super) async fn load_fact(&self, id: &str) {
        let Some(query) = self.queries.find(id).filter(Query::is_card) else {
            self.state.lock().facts.remove(id);
            return;
        };
        let data = query.fetch(&self.http, "", &Map::new()).await;
        let value = data.ok().and_then(|data| query.short(&data));
        let now = crate::localtime::now();
        let mut s = self.state.lock();
        let fact = s.facts.entry(id.to_string()).or_default();
        fact.failed = value.is_none();
        if let Some(value) = value {
            (fact.value, fact.at) = (value, format!("{:02}:{:02}", now.hour(), now.minute()));
        }
    }

    /// An interface was changed or deleted, so what it said before counts no
    /// longer. One that nobody may ask again and again leaves the start page.
    pub fn interface_changed(&self, id: &str) -> Res<()> {
        let mut s = self.state.lock();
        s.facts.remove(id);
        s.asked.remove(&Ask::Fact(id.to_string()));
        drop(s);
        self.wake.notify_one();
        self.touch();
        let kind = format!("{TOOL}{id}");
        let mut home = self.config().home.clone();
        let fits = self.queries.find(id).is_some_and(|query| query.is_card());
        if fits || !home.iter().any(|tile| tile.kind == kind) {
            return Ok(());
        }
        home.retain(|tile| tile.kind != kind);
        if home.is_empty() {
            home.push(Tile { kind: "weather".into() });
        }
        self.set_config(&json!({"home": home})).map(drop)
    }
}

fn music_card(music: &Snapshot, songs: usize) -> Card {
    let cover = scene::Cover(None);
    if music.title.is_empty() {
        let artist = if songs > 0 { format!("本地 {songs} 首") } else { String::new() };
        return Card::Music { title: "未播放".into(), artist, status: String::new(), playing: false, cover };
    }
    Card::Music {
        title: music.title.clone(),
        artist: music.artist.clone(),
        status: if music.playing { "正在播放" } else { "已暂停" }.into(),
        playing: music.playing,
        cover,
    }
}
