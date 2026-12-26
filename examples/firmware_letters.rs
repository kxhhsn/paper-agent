//! Draws the letters for what the firmware of the PaperS3 shows by itself,
//! with the fonts of the pages: `cargo run --example firmware_letters`.
//!
//! Only those that `firmware/src/texts.h` needs are kept. The file is one zlib
//! stream of 16-bit numbers and bits, see `Letters` in `firmware/src/pages.h`.

use std::collections::BTreeSet;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use paper_agent::render::canvas::{Gray, Rect};
use paper_agent::render::text::{Fonts, H, Style, V, bold, digits, regular};

/// The sign of a battery without its charge, and both ends of a label.
const SIGNS: [(char, usize); 3] = [('\u{e000}', 4), ('\u{e001}', 2), ('\u{e002}', 2)];
const SIZE: i32 = 700;
const AT: i32 = 200;

fn letter(fonts: &mut Fonts, ch: char, style: Style) -> (Gray, i32) {
    let mut im = Gray::new(SIZE as usize, SIZE as usize, 255);
    match ch {
        '\u{e000}' => {
            im.round_rect((AT, AT - 11, AT + 44, AT + 11), 5, 2, 0);
            im.fill_rect(Rect::new(AT + 45, AT - 5, AT + 49, AT + 6), 0);
            (im, 57)
        }
        '\u{e001}' | '\u{e002}' => {
            // A whole label of which one end is kept.
            let left = if ch == '\u{e001}' { AT } else { AT - 74 };
            im.round_rect((left, AT - 26, left + 99, AT + 26), 26, 0, 0);
            let rest = if ch == '\u{e001}' { AT + 26 } else { AT - 74 };
            im.fill_rect(Rect::new(rest, AT - 26, rest + 74, AT + 27), 255);
            (im, 26)
        }
        _ => {
            let text = ch.to_string();
            fonts.text(&mut im, AT, AT, &text, style, 0, H::Left, V::Middle);
            (im, fonts.width(&text, style))
        }
    }
}

fn main() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("firmware");
    let source = std::fs::read_to_string(folder.join("src/texts.h")).unwrap();
    // The same order as `Font` in the firmware.
    let styles = [digits(275), bold(46), bold(30), regular(28), digits(23)];
    let names = ["Time", "Head", "Label", "Text", "Small"];
    let ascii = || (' '..='~').collect::<BTreeSet<char>>();
    let mut wanted = [
        BTreeSet::from_iter("0123456789:-".chars()),
        BTreeSet::from_iter("0123456789".chars()),
        BTreeSet::new(),
        ascii(),
        BTreeSet::from_iter("0123456789%".chars()),
    ];
    for line in source.lines() {
        let Some((font, rest)) = line.trim().strip_prefix("TEXT(").and_then(|l| l.split_once(", ")) else { continue };
        let text = &rest[rest.find('"').unwrap() + 1..rest.rfind('"').unwrap()];
        let font = names.iter().position(|name| *name == font).expect("a font of the firmware");
        // Where something is filled in are only letters of the same kinds.
        wanted[font].extend(text.replace("%d", "").replace("%s", "").chars());
    }
    for (sign, font) in SIGNS {
        wanted[font].insert(sign);
    }
    let mut fonts = Fonts::load();
    assert!(fonts.has_chinese, "Noto Sans CJK is needed");
    let (mut table, mut bits, mut count) = (Vec::new(), Vec::new(), 0u16);
    for (font, letters) in wanted.iter().enumerate() {
        for ch in letters {
            let (mut im, advance) = letter(&mut fonts, *ch, styles[font]);
            im.threshold(None);
            let black = |x: usize, y: usize| im.px[y * im.w + x] == 0;
            let columns: Vec<usize> = (0..im.w).filter(|x| (0..im.h).any(|y| black(*x, y))).collect();
            let rows: Vec<usize> = (0..im.h).filter(|y| (0..im.w).any(|x| black(x, *y))).collect();
            let (x0, x1) = columns.first().zip(columns.last()).map_or((AT as usize, AT as usize), |(a, b)| (*a, b + 1));
            let (y0, y1) = rows.first().zip(rows.last()).map_or((AT as usize, AT as usize), |(a, b)| (*a, b + 1));
            let numbers =
                [*ch as i32, font as i32, x0 as i32 - AT, y0 as i32 - AT, (x1 - x0) as i32, (y1 - y0) as i32, advance];
            table.extend(numbers.iter().flat_map(|n| (*n as u16).to_le_bytes()));
            for y in y0..y1 {
                for x in (x0..x1).step_by(8) {
                    bits.push((0..8).fold(0u8, |byte, i| byte << 1 | (x + i < x1 && black(x + i, y)) as u8));
                }
            }
            count += 1;
        }
    }
    let mut file = count.to_le_bytes().to_vec();
    file.extend(table);
    file.extend(bits);
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::best());
    packed.write_all(&file).unwrap();
    let packed = packed.finish().unwrap();
    std::fs::write(folder.join("letters.bin"), &packed).unwrap();
    println!("{count} letters, {} bytes, {} in the firmware", file.len(), packed.len());
}
