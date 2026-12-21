//! An issue's images: each as far as it has come, on its way, refused, or
//! ready to draw at whatever size the screen gives it, and how this
//! terminal draws them. The Issues screen and the program's issue tab each
//! keep a gallery of their own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use image::DynamicImage;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, StatefulWidget};
use ratatui_image::picker::cap_parser::QueryStdioOptions;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::StatefulProtocol;
use ratatui_image::{FilterType, Resize, StatefulImage};

use crate::Palette;
use crate::draw::fg;
use crate::markdown;

pub(crate) enum Picture {
    Loading,
    Failed(String),
    Ready {
        /// Its size in pixels.
        width: u32,
        height: u32,
        /// Drawn in the text through the screen's `&self`, and resized as
        /// it is drawn.
        protocol: Box<RefCell<StatefulProtocol>>,
        /// The same, drawn on the whole screen. Two keep their own sizes:
        /// one would be encoded again at every frame drawing it at both.
        whole: Box<RefCell<StatefulProtocol>>,
    },
}

impl Picture {
    pub(crate) fn new(image: DynamicImage, picker: &Picker) -> Self {
        Picture::Ready {
            width: image.width(),
            height: image.height(),
            whole: Box::new(RefCell::new(picker.new_resize_protocol(image.clone()))),
            protocol: Box::new(RefCell::new(picker.new_resize_protocol(image))),
        }
    }

    /// The cells it takes in at most `columns` by `rows`, keeping its shape:
    /// at its own size, or smaller to fit. Drawn in characters, which show
    /// more of it the more of them there are, it grows to `growth` times its
    /// size where it fits; a terminal's graphics never grow it.
    pub(crate) fn fit(&self, columns: u16, rows: u16, growth: f64, picker: &Picker) -> (u16, u16) {
        let Picture::Ready { width, height, .. } = self else {
            return (0, 0);
        };
        let font = picker.font_size();
        let natural_cols = f64::from(*width) / f64::from(font.width.max(1));
        let natural_rows = f64::from(*height) / f64::from(font.height.max(1));
        let most = (f64::from(columns) / natural_cols).min(f64::from(rows) / natural_rows);
        let scale = most.min(if is_cells(picker) { growth } else { 1.0 });
        let cells = |n: f64, cap: u16| ((n * scale).ceil() as u16).clamp(1, cap.max(1));
        (cells(natural_cols, columns), cells(natural_rows, rows))
    }
}

/// Whether images draw as characters, which can be drawn in part and
/// copied, rather than as a terminal's graphics, which cannot.
pub(crate) fn is_cells(picker: &Picker) -> bool {
    picker.protocol_type() == ProtocolType::Halfblocks
}

/// How much bigger than its own size an image in the text grows, drawn in
/// characters: enough to read a screenshot, not so much an icon fills the
/// screen. On the whole screen an image grows as large as fits.
const INLINE_GROWTH: f64 = 2.0;

/// The most rows a picture in the text takes, of a view `rows` high: a
/// third of it, so a screenshot shows beside the text around it rather
/// than in place of it. Enter shows it on the whole screen.
fn inline_rows(rows: u16) -> u16 {
    (rows / 3).max(6)
}

/// How a picture's pixels are blended as it is resized to its cells: sharp
/// for text in screenshots, and quick enough to redo as the view resizes.
const RESIZE_FILTER: FilterType = FilterType::CatmullRom;

/// The longest side an image is kept at: more than any terminal shows, and
/// a pasted 4K screenshot would otherwise sit in memory whole.
const IMAGE_SIDE: u32 = 2400;

/// The image `bytes` hold, made no bigger than IMAGE_SIDE.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let image = image::load_from_memory(bytes)
        .map_err(|err| format!("not an image treetop reads: {err}"))?;
    if image.width().max(image.height()) > IMAGE_SIDE {
        return Ok(image.resize(
            IMAGE_SIDE,
            IMAGE_SIDE,
            image::imageops::FilterType::Triangle,
        ));
    }
    Ok(image)
}

/// The images read, by URL, and how this terminal draws them.
pub struct Gallery {
    pub(crate) pictures: HashMap<String, Picture>,
    pub(crate) picker: Picker,
    /// Whether the terminal has been asked how it draws images; images are
    /// fetched only once it has, so each is made for the terminal.
    pub(crate) has_asked_terminal: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Gallery {
            pictures: HashMap::new(),
            picker: Picker::halfblocks(),
            has_asked_terminal: false,
        }
    }
}

impl Gallery {
    pub fn has_asked_terminal(&self) -> bool {
        self.has_asked_terminal
    }

    /// Asks the terminal how it draws images: in its own graphics where it
    /// has them, through tmux too, else in characters, which any terminal
    /// shows. Call it on the terminal's raw screen, between reading keys; a
    /// terminal that does not answer holds the screen up to half a second,
    /// once.
    pub fn ask_terminal(&mut self) {
        let options = QueryStdioOptions {
            timeout: Duration::from_millis(500),
            ..QueryStdioOptions::default()
        };
        self.picker =
            Picker::from_query_stdio_with_options(options).unwrap_or_else(|_| Picker::halfblocks());
        self.has_asked_terminal = true;
        self.pictures.clear();
    }

    /// Takes `url` as on its way: true when it was not asked for yet, and
    /// is to be fetched.
    pub fn want(&mut self, url: &str) -> bool {
        if !self.has_asked_terminal || self.pictures.contains_key(url) {
            return false;
        }
        self.pictures.insert(url.to_string(), Picture::Loading);
        true
    }

    /// The image at `url` has been read, or could not be.
    pub fn arrived(&mut self, url: String, result: Result<DynamicImage, String>) {
        let picture = match result {
            Ok(image) => Picture::new(image, &self.picker),
            Err(err) => Picture::Failed(err),
        };
        self.pictures.insert(url, picture);
    }

    /// How a picture fills the cells it is given: characters grow it to
    /// them, a terminal's graphics only ever shrink it. Either way its
    /// pixels are blended, not picked one in so many, which would drop
    /// thin strokes and leave a shrunk screenshot jagged.
    fn resize(&self) -> Resize {
        if is_cells(&self.picker) {
            Resize::Scale(Some(RESIZE_FILTER))
        } else {
            Resize::Fit(Some(RESIZE_FILTER))
        }
    }

    /// Whether the image at `url` has been read and can be drawn.
    pub fn is_ready(&self, url: &str) -> bool {
        matches!(self.pictures.get(url), Some(Picture::Ready { .. }))
    }

    pub(crate) fn get(&self, url: &str) -> Option<&Picture> {
        self.pictures.get(url)
    }

    /// The rows the image at `url` takes in text `columns` wide, in a view
    /// `rows` high: its picture, then a line naming it.
    pub fn rows(&self, url: &str, columns: u16, rows: u16) -> u16 {
        match self.pictures.get(url) {
            Some(picture @ Picture::Ready { .. }) => {
                picture
                    .fit(columns, inline_rows(rows), INLINE_GROWTH, &self.picker)
                    .1
                    + 1
            }
            _ => 1,
        }
    }

    /// The line under a picture: its name, and how it is coming along.
    pub fn caption(&self, url: &str, alt: &str, p: &Palette) -> Line<'static> {
        let mut spans = markdown::image_line(alt, p).spans;
        let note = match self.pictures.get(url) {
            None | Some(Picture::Loading) => "  loading...".to_string(),
            Some(Picture::Failed(err)) => format!("  could not show it: {err}"),
            Some(Picture::Ready { .. }) => String::new(),
        };
        spans.push(Span::styled(note, fg(p.muted)));
        Line::from(spans)
    }

    /// Draws the image at `url` in the text, `height` rows in all as `rows`
    /// gave them, from its row `skip` on into `shown`: the picture, and
    /// `caption` on its last row.
    pub fn draw(
        &self,
        frame: &mut Frame,
        url: &str,
        caption: Line<'static>,
        shown: Rect,
        skip: u16,
        height: u16,
    ) {
        let rows = height - 1;
        // The note where graphics cannot be drawn in part, as the caption's.
        let muted = caption
            .spans
            .last()
            .map(|span| span.style)
            .unwrap_or_default();
        // The caption is the last row; the picture the ones above.
        if skip + shown.height > rows {
            let at = Rect::new(shown.x, shown.y + shown.height - 1, shown.width, 1);
            frame.render_widget(Paragraph::new(caption), at);
        }
        let Some(picture @ Picture::Ready { protocol, .. }) = self.pictures.get(url) else {
            return;
        };
        let picture_rows = rows.saturating_sub(skip).min(shown.height);
        if picture_rows == 0 {
            return;
        }
        // Fitted to the rows it was given, it is as wide as then.
        let (columns, _) = picture.fit(shown.width, rows, INLINE_GROWTH, &self.picker);
        let resize = self.resize();
        if skip == 0 && picture_rows == rows {
            let area = Rect::new(shown.x, shown.y, columns, rows);
            frame.render_stateful_widget(
                StatefulImage::default().resize(resize),
                area,
                &mut *protocol.borrow_mut(),
            );
        } else if is_cells(&self.picker) {
            // Characters can be drawn whole aside and copied in part, so a
            // picture scrolls a row at a time.
            let mut aside = Buffer::empty(Rect::new(0, 0, columns, rows));
            StatefulImage::default().resize(resize).render(
                aside.area,
                &mut aside,
                &mut *protocol.borrow_mut(),
            );
            let buffer = frame.buffer_mut();
            for row in 0..picture_rows {
                for column in 0..columns {
                    buffer[(shown.x + column, shown.y + row)] = aside[(column, skip + row)].clone();
                }
            }
        } else {
            // A terminal's graphics cannot be drawn in part.
            let area = Rect::new(shown.x, shown.y, shown.width, picture_rows);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "  scroll to see the picture whole",
                    muted.add_modifier(Modifier::ITALIC),
                )),
                area,
            );
        }
    }

    /// Draws the image at `url` as large as fits, centred in `inner`.
    pub fn draw_whole(&self, frame: &mut Frame, url: &str, inner: Rect, p: &Palette) {
        match self.pictures.get(url) {
            Some(picture @ Picture::Ready { whole, .. }) => {
                let (columns, rows) =
                    picture.fit(inner.width, inner.height, f64::MAX, &self.picker);
                let centered = Rect::new(
                    inner.x + (inner.width - columns) / 2,
                    inner.y + (inner.height - rows) / 2,
                    columns,
                    rows,
                );
                let resize = self.resize();
                frame.render_stateful_widget(
                    StatefulImage::default().resize(resize),
                    centered,
                    &mut *whole.borrow_mut(),
                );
            }
            Some(Picture::Failed(err)) => frame.render_widget(
                Paragraph::new(format!("could not show it: {err}")).style(fg(p.danger)),
                inner,
            ),
            _ => frame.render_widget(Paragraph::new("loading...").style(fg(p.muted)), inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui_image::FontSize;

    use super::*;

    /// Whether drawing the picture at `url` encoded it again, small or large.
    fn encoded(gallery: &Gallery, url: &str) -> bool {
        let Some(Picture::Ready {
            protocol, whole, ..
        }) = gallery.get(url)
        else {
            panic!("not ready");
        };
        let small = protocol.borrow_mut().last_encoding_result().is_some();
        let large = whole.borrow_mut().last_encoding_result().is_some();
        small || large
    }

    /// A picture shown large over the text it sits in is drawn there too,
    /// small; neither is encoded again on the next frame, or on opening it
    /// once more, so it opens and closes without the screen stalling.
    #[test]
    fn a_picture_shown_large_over_its_text_is_not_encoded_again_each_frame() {
        #[allow(deprecated)] // The query is the only other way to name a font size.
        let mut picker = Picker::from_fontsize(FontSize::new(10, 20));
        picker.set_protocol_type(ProtocolType::Sixel);
        let mut gallery = Gallery {
            picker,
            has_asked_terminal: true,
            ..Gallery::default()
        };
        let shot = image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 40, 40]));
        gallery.arrived("shot".into(), Ok(DynamicImage::ImageRgb8(shot)));
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let caption = || Line::from("shot");
        let mut frame = |is_shown: bool| {
            terminal
                .draw(|frame| {
                    let rows = gallery.rows("shot", 60, 40);
                    gallery.draw(frame, "shot", caption(), Rect::new(0, 0, 60, rows), 0, rows);
                    if is_shown {
                        gallery.draw_whole(frame, "shot", frame.area(), &Palette::default());
                    }
                })
                .unwrap();
            encoded(&gallery, "shot")
        };
        assert!(frame(true), "the first frame encodes it");
        assert!(!frame(true), "the next frame encodes it again");
        assert!(!frame(false), "closing it encodes it again");
        assert!(!frame(true), "opening it again encodes it again");
    }

    /// A screenshot shrunk to the cells it is given keeps its thin strokes
    /// as grey rather than dropping or doubling them, which reads as
    /// pixelated in a terminal that draws images, such as foot's sixels.
    #[test]
    fn a_shrunk_picture_blends_its_pixels_rather_than_dropping_them() {
        #[allow(deprecated)] // The query is the only other way to name a font size.
        let mut picker = Picker::from_fontsize(FontSize::new(10, 20));
        picker.set_protocol_type(ProtocolType::Sixel);
        let mut gallery = Gallery {
            picker,
            has_asked_terminal: true,
            ..Gallery::default()
        };
        // Black and white columns a pixel wide, at four times the cells.
        let stripes = image::RgbImage::from_fn(400, 80, |x, _| {
            image::Rgb(if x % 2 == 0 { [0; 3] } else { [255; 3] })
        });
        gallery.arrived("shot".into(), Ok(DynamicImage::ImageRgb8(stripes)));
        let mut terminal = Terminal::new(TestBackend::new(10, 1)).unwrap();
        terminal
            .draw(|frame| gallery.draw_whole(frame, "shot", frame.area(), &Palette::default()))
            .unwrap();
        let sixel: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        // Its colours, as percentages of red, green and blue.
        let colours: Vec<&str> = sixel
            .split('#')
            .filter_map(|register| register.split_once(";2;").map(|(_, rgb)| rgb))
            .collect();
        assert!(!colours.is_empty(), "no sixel drawn: {sixel:?}");
        assert!(
            colours
                .iter()
                .any(|rgb| !rgb.starts_with("0;0;0") && !rgb.starts_with("100;100;100")),
            "only black and white survived the shrink: {colours:?}"
        );
    }
}
