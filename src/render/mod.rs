//! Drawing for the panels.

pub mod canvas;
pub mod home;
pub mod note;
pub mod pages;
pub mod scene;
pub mod store;
pub mod text;

use canvas::Rect;

/// The panels that pages are laid out for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Panel {
    /// 960×540 with touch: PaperS3 and every browser.
    #[default]
    Wide,
    /// 400×300 with three keys: the Zectrix NOTE4.
    Note,
}

impl Panel {
    pub fn size(self) -> (usize, usize) {
        match self {
            Self::Wide => (pages::W, pages::H_PX),
            Self::Note => (note::W, note::H_PX),
        }
    }

    /// The cover on the page of the song that is played.
    pub fn song_cover(self) -> Rect {
        match self {
            Self::Wide => pages::MUSIC_COVER,
            Self::Note => note::MUSIC_COVER,
        }
    }

    /// How many songs a page of the list has.
    pub const fn list_rows(self) -> usize {
        match self {
            Self::Wide => pages::LIST_ROWS,
            Self::Note => note::LIST_ROWS,
        }
    }

    /// The cover on a card of the start page. The large panel has a sign
    /// there, because shades of gray take a slow refresh.
    pub fn card_cover(self, count: usize, index: usize) -> Option<Rect> {
        match self {
            Self::Wide => None,
            // Half a line has no room for one.
            Self::Note if count > 3 && index >= 2 => None,
            Self::Note => note::home_cards(count).get(index).copied().map(note::card_cover),
        }
    }
}
