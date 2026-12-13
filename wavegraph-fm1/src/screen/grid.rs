//! WaveGraph lettering and field selection over the BSP text grid.
use super::style::RowColors;
use core::ops::Range;
use fm1_graphics::embedded_graphics::pixelcolor::raw::ToBytes;
use fm1_graphics::{Rgb565, TextGrid as Grid, TextUpdate};
use fm1_rticx::bsp::display::{Display, Error};
use fm1_rticx::time::Clock;

const CELL_W: u16 = Grid::CELL_WIDTH;
const CELL_H: u16 = Grid::CELL_HEIGHT;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Highlight {
    row: usize,
    columns: Range<usize>,
    colors: RowColors,
}

/// Fixed dashboard cells with native-size panel lettering.
#[derive(Debug)]
pub struct TextGrid {
    grid: Grid,
    highlight: Option<Highlight>,
}

impl TextGrid {
    /// Number of character columns on the display.
    pub const COLUMNS: usize = Grid::COLUMNS;

    /// Start with a blank, clean grid over an existing background of this color.
    #[must_use]
    pub const fn with_background(background: Rgb565) -> Self {
        Self {
            grid: Grid::with_background(background),
            highlight: None,
        }
    }

    /// Restore the SEQ title and transport cells covered by the corner digit.
    pub(super) fn uncover_channel_badge(&mut self) {
        let badge = super::lettering::BADGE;
        let columns = badge.width().div_ceil(usize::from(CELL_W));
        let rows = badge.height().div_ceil(usize::from(CELL_H));
        self.grid.invalidate_rect(0..columns, 0..rows);
    }

    /// Update a row of ASCII text, clipping at the right edge. Coordinates
    /// outside the grid are ignored.
    pub fn text(&mut self, x: usize, y: usize, text: impl AsRef<[u8]>, ink: Rgb565) {
        self.grid.text(x, y, text, ink);
    }

    /// Move the selected field, repainting both the old and new span of cells.
    pub(super) fn highlight(&mut self, row: usize, columns: Range<usize>, colors: RowColors) {
        let next = Highlight {
            row,
            columns,
            colors,
        };
        if self.highlight.as_ref() != Some(&next) {
            self.grid
                .invalidate_rect(next.columns.clone(), row..row + 1);
            if let Some(old) = self.highlight.replace(next) {
                self.grid.invalidate_rect(old.columns, old.row..old.row + 1);
            }
        }
    }

    /// Write a right-aligned unsigned decimal field, padding with spaces.
    /// Width is capped at the number of columns. Overflow fills the field with stars.
    pub fn number(&mut self, x: usize, y: usize, width: usize, value: u32, ink: Rgb565) {
        self.grid.number(x, y, width, value, ink);
    }

    /// Write a right-aligned decimal field with an explicit `+` or `-` sign.
    /// Padding and overflow follow [`Self::number`].
    pub fn signed_number(&mut self, x: usize, y: usize, width: usize, value: i32, ink: Rgb565) {
        self.grid.signed_number(x, y, width, value, ink);
    }

    // An error or cancellation leaves the dirty cells pending.
    pub(super) async fn paint_async(
        &mut self,
        lcd: &mut Display,
        delay: &mut Clock,
        viewport: super::Viewport,
    ) -> Result<(), Error> {
        let Some(update) = self.grid.pending() else {
            return Ok(());
        };
        let mut lcd = super::PanelDisplay::new(lcd, delay, viewport)?;
        Self::paint(update, self.highlight.as_ref(), &mut lcd).await
    }

    pub(super) async fn paint_panel(
        &mut self,
        lcd: &mut super::PanelDisplay<'_>,
    ) -> Result<(), Error> {
        let Some(update) = self.grid.pending() else {
            // The caller may already have queued non-text panel graphics.
            return lcd.flush().await;
        };
        Self::paint(update, self.highlight.as_ref(), lcd).await
    }

    async fn paint(
        update: TextUpdate<'_>,
        highlight: Option<&Highlight>,
        lcd: &mut super::PanelDisplay<'_>,
    ) -> Result<(), Error> {
        for cell in update.cells() {
            let (x, y) = (cell.x, cell.y);
            let colors = highlight
                .filter(|h| {
                    h.row == usize::from(y / CELL_H) && h.columns.contains(&usize::from(x / CELL_W))
                })
                .map_or(RowColors::new(cell.background, cell.ink), |h| h.colors);
            let mask = super::lettering::GRID.glyph(cell.ch);
            // Every pixel in a cell uses the same ink and background. Blend
            // the four coverage levels once, then expand four pixels per byte.
            let palette = [0, 1, 2, 3].map(|coverage| {
                let mut pixel = colors.fill.to_be_bytes();
                super::lettering::blend(&mut pixel, colors.ink, coverage);
                pixel
            });
            let mut pixels = [[0; 2]; (CELL_W * CELL_H) as usize];
            for (out, &packed) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(mask.packed()) {
                *out = [6, 4, 2, 0].map(|shift| palette[usize::from((packed >> shift) & 3)]);
            }
            lcd.write_rect(x, y, CELL_W, CELL_H, &mut pixels).await?;
        }
        lcd.flush().await?;
        update.commit();
        Ok(())
    }
}
