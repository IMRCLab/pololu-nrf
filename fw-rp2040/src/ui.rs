//! Text drawing helpers shared by the demo menu and the demos.
//!
//! The 128×64 display fits six lines of `FONT_6X10` text, 21 characters each.
//! Rows are numbered from 0 (top) to 5 (bottom); the top row is usually a
//! title bar (see [`draw_title`]).

use core::fmt::Write as _;

use embedded_graphics::{
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};

use crate::board::display::Display;

/// Height of one text row in pixels.
pub const ROW_HEIGHT: i32 = 10;
/// Number of text rows on the display.
pub const ROWS: i32 = 6;
/// The display is 128 pixels wide.
const WIDTH: u32 = 128;

/// Fixed-size text buffer for formatting without an allocator.
pub struct TextBuf {
    buf: [u8; 24],
    len: usize,
}

impl core::fmt::Write for TextBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let dst = self.buf.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        dst.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

impl TextBuf {
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

/// Writes formatted text into a fresh [`TextBuf`] (cut off after 24 bytes).
pub fn format(args: core::fmt::Arguments) -> TextBuf {
    let mut text = TextBuf {
        buf: [0; 24],
        len: 0,
    };
    let _ = text.write_fmt(args);
    text
}

/// Clears the whole frame buffer.
pub fn clear(display: &mut Display) {
    display.clear();
}

/// Draws `text` in text row `row`, replacing what was there. With `inverted`,
/// the row is drawn as light text on a filled bar (used for the selection).
pub fn draw_row(display: &mut Display, row: i32, text: &str, inverted: bool) {
    let (background, foreground) = if inverted {
        (BinaryColor::On, BinaryColor::Off)
    } else {
        (BinaryColor::Off, BinaryColor::On)
    };
    let y = row * ROW_HEIGHT;
    Rectangle::new(Point::new(0, y), Size::new(WIDTH, ROW_HEIGHT as u32))
        .into_styled(PrimitiveStyle::with_fill(background))
        .draw(&mut **display)
        .unwrap();
    let style = MonoTextStyle::new(&FONT_6X10, foreground);
    Text::with_baseline(text, Point::new(1, y), style, Baseline::Top)
        .draw(&mut **display)
        .unwrap();
}

/// Draws the title bar (row 0): `title` on the left, the battery voltage
/// (rounded to 10 mV) on the right.
pub fn draw_title(display: &mut Display, title: &str, battery_millivolts: u32) {
    draw_row(display, 0, title, false);
    let centivolts = (battery_millivolts + 5) / 10;
    let text = format(format_args!(
        "{}.{:02}V",
        centivolts / 100,
        centivolts % 100
    ));
    let right_top = TextStyleBuilder::new()
        .alignment(Alignment::Right)
        .baseline(Baseline::Top)
        .build();
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Text::with_text_style(text.as_str(), Point::new(127, 0), style, right_top)
        .draw(&mut **display)
        .unwrap();
}
