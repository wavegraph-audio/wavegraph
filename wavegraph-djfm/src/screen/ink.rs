//! The USB display retains one byte per pixel. Each byte selects an
//! exact RGB565 word in flash. The palette never changes, so a dirty
//! rectangle can be sent without changing the meaning of any other pixel.
//! The demo's recorded spectral peaks can use arbitrary RGB565 values and
//! keep their original two-byte storage.

use super::*;

/// A palette index constructed only from a named color or a waveform tint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Ink(u8);

impl PixelColor for Ink {
    type Raw = ();
}

/// Keep the index and the corresponding display word in the same table.
/// Counting entries at compile time keeps a new color from silently
/// overlapping the range reserved for waveforms.
macro_rules! colors {
    ($($(#[$attr:meta])* $name:ident = $value:expr),* $(,)?) => {
        #[repr(u8)]
        #[allow(non_camel_case_types, clippy::upper_case_acronyms, reason = "Each field names a palette constant.")]
        enum Slot { $($(#[$attr])* $name),* }
        $($(#[$attr])* pub(super) const $name: Ink = Ink(Slot::$name as u8);)*
        const SOLID: &[Rgb565] = &[$($(#[$attr])* $value),*];
    };
}

const BASE: [u32; 2] = [0x6edecb, 0xffaa66];
const SILVER: DialColors<u32> = palette::TB303_DIAL;

colors! {
    BLACK = Rgb565::BLACK,
    PURE_WHITE = Rgb565::WHITE,
    MINT = rgb565(BASE[0]),
    APRICOT = rgb565(BASE[1]),
    WHITE = rgb565(rack::TEXT),
    MUTED = rgb565(rack::MUTED),
    // Steps of eight survive RGB565 quantization on the five-bit channels.
    INK = rgb565(0x080808),
    BACK = rgb565(0x101010),
    PLATE = rgb565(0x181818),
    SELECTED_PLATE = rgb565(0x282828),
    EDGE = rgb565(0x404040),
    AXIS = rgb565(0x455762),
    BAR = rgb565(0x3d4c56),
    BEAT = rgb565(0x253138),
    LIVE = rgb565(rack::LIVE),
    HOT = rgb565(rack::HOT),
    PEAK = rgb565(rack::PEAK),
    DELAY = rgb565(rack::DELAY),
    AMBER = Rgb565::new(31, 40, 0),
    RED = Rgb565::new(31, 14, 7),
    SKIRT = rgb565(SILVER.skirt),
    CAP = rgb565(SILVER.cap),
    BEVEL = rgb565(SILVER.bevel),
    POINTER = rgb565(SILVER.pointer),
    #[cfg(feature = "hercules")] BLUE = rgb565(0x389aff),
    #[cfg(feature = "hercules")] GREEN = rgb565(0x50ed82),
    #[cfg(feature = "browser")] ICE = rgb565(0x99d4ff),
    #[cfg(feature = "browser")] GLASS = rgb565(0x000808),
    #[cfg(feature = "browser")] GRID = rgb565(0x103021),
    #[cfg(feature = "browser")] GRID_CENTER = rgb565(0x215539),
    #[cfg(feature = "browser")] LOGO_SHADOW = Rgb565::new(0, 17, 4),
    #[cfg(feature = "browser")] LOGO_BODY = Rgb565::new(0, 35, 7),
    #[cfg(feature = "browser")] LOGO_EDGE = Rgb565::new(6, 63, 15),
    #[cfg(feature = "browser")] MODEL = rgb565(0xff168a),
    #[cfg(feature = "browser")] HIGHLIGHT = rgb565(0xff94cf),
    // Keep the unplayable time beyond a file distinct from silence
    // (black) and the controls (0x101010 and 0x181818).
    #[cfg(feature = "browser")] OUTSIDE = rgb565(0x202020),
    #[cfg(feature = "browser")] LEMON = rgb565(0xfff04e),
    #[cfg(feature = "browser")] AQUA = rgb565(0x20ddff),
    #[cfg(feature = "browser")] VIOLET = rgb565(0xab69ff),
}

pub(super) const DECK: [Ink; 2] = [MINT, APRICOT];

// The demo keeps its two played colors. USB uses one green ramp
// with eight PWAV intensities and another eight behind the cursor.
const PLAYED: u8 = u8::MAX - 1;
#[cfg(feature = "browser")]
const RAMP: u8 = PLAYED - 16;
#[cfg(feature = "browser")]
const SPECTRUM: u8 = RAMP - 14;
#[cfg(feature = "browser")]
const _: () = assert!(SOLID.len() <= SPECTRUM as usize);
#[cfg(not(feature = "browser"))]
const _: () = assert!(SOLID.len() <= PLAYED as usize);

const fn colors() -> [Rgb565; 256] {
    let mut table = [Rgb565::BLACK; 256];
    let mut n = 0;
    while n < SOLID.len() {
        table[n] = SOLID[n];
        n += 1;
    }

    // A nonempty subset of three bands has a mask of 1..=7. Use
    // equal weights for its active bands in the desktop color rule.
    // Precompute bright and played colors, avoiding divisions at draw time.
    #[cfg(feature = "browser")]
    {
        let mut mask = 1_u16;
        while mask <= 7 {
            let weights = [mask & 1, (mask >> 1) & 1, (mask >> 2) & 1];
            let [r, g, b] = wavegraph_dj_core::band_color(weights);
            let index = SPECTRUM as usize + mask as usize - 1;
            table[index] = Rgb565::new(r >> 3, g >> 2, b >> 3);
            table[index + 7] = Rgb565::new(r >> 4, g >> 3, b >> 4);
            mask += 1;
        }

        // Quantize first, then attenuate the individual 5/6/5 channels.
        // At level j, brightness is (7 + j) / 14. All products fit usize.
        let [_, r, g, b] = wavegraph_dj_core::WAVEFORM_FALLBACK.to_be_bytes();
        let (r, g, b) = (r >> 3, g >> 2, b >> 3);
        let mut j = 0;
        while j < 8 {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "The scaled channel cannot exceed v."
            )]
            const fn scale(v: u8, j: usize) -> u8 {
                ((v as usize * (7 + j)) / 14) as u8
            }
            let (r, g, b) = (scale(r, j), scale(g, j), scale(b, j));
            table[RAMP as usize + j] = Rgb565::new(r, g, b);
            table[RAMP as usize + 8 + j] = Rgb565::new(r / 2, g / 2, b / 2);
            j += 1;
        }
    }
    let mut deck = 0;
    while deck < 2 {
        let [_, r, g, b] = BASE[deck].to_be_bytes();
        table[PLAYED as usize + deck] = Rgb565::new((r >> 3) / 3, (g >> 2) / 3, (b >> 3) / 3);
        deck += 1;
    }
    table
}

static COLORS: [Rgb565; 256] = colors();

impl Ink {
    #[cfg(feature = "browser")]
    pub(super) fn tint(column: u8, dim: bool) -> Self {
        Self(RAMP + (column >> 5) + 8 * u8::from(dim))
    }

    #[cfg(feature = "browser")]
    pub(super) fn analyzed(column: u8, dim: bool) -> Self {
        let hue = column >> 5;
        if hue == 7 {
            Self::tint(column, dim)
        } else {
            Self(SPECTRUM + hue + 7 * u8::from(dim))
        }
    }

    pub(super) fn played(deck: usize) -> Self {
        Self([PLAYED, PLAYED + 1][deck])
    }
}

impl From<Ink> for Rgb565 {
    #[inline]
    fn from(ink: Ink) -> Self {
        COLORS[usize::from(ink.0)]
    }
}

/// Only the demo needs arbitrary RGB565 values. USB uses the spectral
/// palette and a shared green ramp for unanalyzed export peaks.
pub(crate) trait Stored: Copy + From<Ink> {
    fn peak(deck: usize, row: u16) -> (u8, u8, Self);
}

impl Stored for Rgb565 {
    fn peak(deck: usize, row: u16) -> (u8, u8, Self) {
        crate::tracks::peak(deck, row)
    }
}

#[cfg(feature = "browser")]
impl Stored for Ink {
    fn peak(_: usize, _: u16) -> (u8, u8, Self) {
        (0, 0, BLACK)
    }
}

#[cfg(test)]
impl PartialEq<Ink> for Rgb565 {
    fn eq(&self, ink: &Ink) -> bool {
        *self == Self::from(*ink)
    }
}

#[cfg(all(test, feature = "browser"))]
mod tests {
    use super::*;

    #[test]
    fn short_dma_row_at_the_bottom_right_uses_absolute_coordinates() {
        let mut pixels = blank();
        let area = Area::new(237, 238, 3, 2);
        let colors = [MINT, RED, APRICOT];
        pixels[239 * WIDTH + 237..].copy_from_slice(&colors);
        let mut row = [[0; 2]; 3];
        area.pack_row(&pixels, 239, &mut row);
        let expected = colors.map(|ink| Rgb565::from(ink).into_storage().to_be_bytes());
        assert_eq!(row, expected);
    }

    #[test]
    fn every_ink_preserves_the_original_rgb565_word_on_the_wire() {
        assert_eq!(size_of::<Pixels>(), 57_600);
        let check = |ink, expected: Rgb565| {
            let mut bytes = [[0; 2]];
            pack(&mut bytes, &[ink]);
            assert_eq!(bytes[0], expected.into_storage().to_be_bytes());
        };
        for (index, &expected) in SOLID.iter().enumerate() {
            check(Ink(u8::try_from(index).expect("solid slot")), expected);
        }
        for (deck, base) in BASE.map(rgb565).into_iter().enumerate() {
            check(
                Ink::played(deck),
                Rgb565::new(base.r() / 3, base.g() / 3, base.b() / 3),
            );
        }
        let base = rgb565(0x68d84a);
        for column in 0..=u8::MAX {
            let intensity = 7 + u16::from(column >> 5);
            let scale = |v| u8::try_from(u16::from(v) * intensity / 14).expect("attenuation");
            let [r, g, b] = [base.r(), base.g(), base.b()].map(scale);
            check(Ink::tint(column, false), Rgb565::new(r, g, b));
            check(Ink::tint(column, true), Rgb565::new(r / 2, g / 2, b / 2));

            let mask = u16::from(column >> 5) + 1;
            if mask == 8 {
                check(Ink::analyzed(column, false), base);
                check(
                    Ink::analyzed(column, true),
                    Rgb565::new(base.r() / 2, base.g() / 2, base.b() / 2),
                );
            } else {
                let [r, g, b] =
                    wavegraph_dj_core::band_color([mask & 1, (mask >> 1) & 1, mask >> 2]);
                check(
                    Ink::analyzed(column, false),
                    Rgb565::new(r >> 3, g >> 2, b >> 3),
                );
                check(
                    Ink::analyzed(column, true),
                    Rgb565::new(r >> 4, g >> 3, b >> 4),
                );
            }
        }
    }

    #[test]
    fn indexed_usb_rectangles_reproduce_the_direct_lcd() {
        use crate::{
            browser::{View, Visual},
            stream::State,
        };
        let mut page = View::default();
        let mut controls = Controls::new();
        for (i, slot) in page.loaded.iter_mut().enumerate() {
            assert!(controls.load_usb(i));
            controls.decks[i].usb_audio = State::Ready;
            let mut track = Visual {
                bpm: 12_850,
                ..Default::default()
            };
            for column in 0..234 {
                track.overview.push(column).expect("PWAV");
            }
            *slot = Some(track);
        }
        let mut indexed = Screen::new();
        indexed.set_page(page.clone());
        let mut pixels = blank();
        let mut lcd = [[0_u8; 2]; WIDTH * WIDTH];
        let mut direct = [Rgb565::BLACK; WIDTH * WIDTH];
        let mut status = Status {
            splash: Some(15),
            ..Default::default()
        };
        for step in 0..8 {
            match step {
                1 => status.splash = None,
                2 => status.levels = [[127, 255], [9, 200]],
                3 => controls.bank = Bank::Fx,
                4 => controls.decks[0].other_amount = 70,
                5 => controls.overview = false,
                6 => controls.browser.browse(1),
                7 => controls.browser.open = false,
                _ => {}
            }
            for area in indexed
                .draw(&mut pixels, &controls, status)
                .into_iter()
                .flatten()
            {
                for y in area.y..area.y + area.h {
                    let start = usize::from(y) * WIDTH + usize::from(area.x);
                    let span = start..start + usize::from(area.w);
                    area.pack_row(&pixels, y, &mut lcd[span]);
                }
            }
            let mut fresh = Screen::new();
            fresh.set_page(page.clone());
            fresh.draw(&mut direct, &controls, status);
            for (&bytes, &color) in lcd.iter().zip(&direct) {
                assert_eq!(bytes, color.into_storage().to_be_bytes(), "step {step}");
            }
        }
    }
}
