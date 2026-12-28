//! PRESETS feedback drawn over the finished channel page.
use super::{
    BAND, PanelDisplay, Selector,
    lettering::{BADGE, GRID},
    mixer::Band,
    outline::{self, EDGE},
    style::RACK,
};
use crate::{instrument::Part, panel::Channel, scope::Window};
use fm1_graphics::embedded_graphics::{
    pixelcolor::raw::ToBytes,
    prelude::{Point, Size},
    text::Alignment,
};
use fm1_rticx::{
    bsp::display::{Display, Error, SIZE},
    time::Clock,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Swap {
    pub(super) channel: Channel,
    pub(super) live: Part,
    pub(super) selected: Part,
}

pub(super) fn draw(band: &mut Band<'_>, channel: Channel, at: Point) {
    let mask = BADGE.frame(channel.index()).expect("one badge per channel");
    band.rect(
        at,
        Size::new(mask.width() as u32, mask.height() as u32),
        RACK.surface,
    );
    band.mask(at, mask, 0, [RACK.ink; 2]);
}

/// Clip the standard PRESETS tile to one full-screen scanline.
pub(super) fn row(pixels: &mut [[u8; 2]], y: u16, channel: Channel) {
    if usize::from(y) < BADGE.height() {
        let mut band = Band::new(pixels, 0, y, BADGE.width() as u16, 1, RACK.surface);
        draw(&mut band, channel, Point::zero());
    }
}

pub(super) async fn paint(
    lcd: &mut Display,
    clock: &mut Clock,
    strip: &mut [[u8; 2]],
    channel: Channel,
) -> Result<(), Error> {
    let (w, h) = (BADGE.width() as u16, BADGE.height() as u16);
    let mut tile = Band::new(strip, 0, 0, w, h, RACK.surface);
    draw(&mut tile, channel, Point::zero());
    let mut lcd = lcd.as_async(clock)?;
    lcd.write_rect_buffered(0, 0, w, h, tile.pixels.as_flattened())
        .await?;
    lcd.flush().await
}

/// The panel owns the untouched rack-colored margin under each gap. Rebuild
/// only the four thin edges in the existing DMA strip, then restore any picker
/// rows crossing the mixer gutters. Clearing a mixer frame takes the same path.
pub(super) async fn outline(
    lcd: &mut PanelDisplay<'_>,
    strip: &mut [[u8; 2]],
    bounds: Window,
    selector: &Selector,
    phase: Option<usize>,
) -> Result<(), Error> {
    let background = if bounds.height == super::WIDTH {
        RACK.face
    } else {
        selector.shade(RACK.face)
    };
    for side in outline::sides(bounds) {
        let area = side.area;
        let pixels = &mut strip[..area.width * area.height];
        pixels.fill(background.to_be_bytes());
        if let Some(phase) = phase {
            side.overlay(pixels, phase, RACK.accent.to_be_bytes());
        }
        selector.overlay(area, pixels);
        lcd.write_rect(
            area.x as u16,
            area.y as u16,
            area.width as u16,
            area.height as u16,
            pixels,
        )
        .await?;
    }
    Ok(())
}

/// Keep the instrument name above the chooser, clear of the channel number.
pub(super) async fn swap(
    lcd: &mut PanelDisplay<'_>,
    strip: &mut [[u8; 2]],
    state: Swap,
    selector: &Selector,
) -> Result<(), Error> {
    for y in (0..BADGE.height() as u16).step_by(BAND) {
        let mut band = Band::new(strip, 0, y, SIZE, BAND as u16, RACK.face);
        if !selector.visible() {
            band.label(
                "PRESETS / INSTRUMENT",
                Point::new(34, 4),
                Alignment::Left,
                RACK.muted,
            );
        }
        for (i, c) in state.selected.name().bytes().enumerate() {
            band.mask(
                Point::new(
                    34 + (i * GRID.width()) as i32,
                    if selector.visible() { 4 } else { 14 },
                ),
                GRID.glyph(c),
                0,
                [RACK.ink; 2],
            );
        }
        band.label(
            "RELEASE EDIT",
            Point::new(224, if selector.visible() { 7 } else { 17 }),
            Alignment::Right,
            RACK.muted,
        );
        // The picker overlaps the lower part of this header.
        selector.overlay(
            Window::new(0, usize::from(y), usize::from(SIZE), BAND),
            band.pixels,
        );
        draw(&mut band, state.channel, Point::new(EDGE as i32, 0));
        lcd.write_rect(0, y, SIZE, BAND as u16, band.pixels).await?;
    }
    Ok(())
}
