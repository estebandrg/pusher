//! Still images from HTML templates: the pure parts (options, naming, photo
//! grids, placeholders). Processes (Chrome capture, ffmpeg) live in the daemon.
//!
//! A template's HTML may carry placeholders: `{{photo1}}`…`{{photoN}}` (the
//! photo slots), `{{text}}`, `{{width}}` and `{{height}}`, and a section
//! `{{#text}}…{{/text}}` that disappears when the variant has no text.

use std::path::{Path, PathBuf};

pub const DEFAULT_WIDTH: u32 = 1080;
pub const DEFAULT_HEIGHT: u32 = 1920;
pub const MIN_SIDE: u32 = 64;
pub const MAX_SIDE: u32 = 4096;
/// Most photo slots a template may lay out.
pub const MAX_SLOTS: usize = 36;
pub const MAX_TEXT_CHARS: usize = 280;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StillFormat {
    Jpeg,
    Png,
    Webp,
}

impl StillFormat {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" => Ok(Self::Jpeg),
            "png" => Ok(Self::Png),
            "webp" => Ok(Self::Webp),
            _ => Err("The file type must be jpeg, png or webp.".into()),
        }
    }
    /// The name the owner uses for it: `jpeg`, `png`, `webp`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }
    /// The ffmpeg output options for this file type.
    pub fn ffmpeg_args(self) -> Vec<&'static str> {
        match self {
            Self::Jpeg => vec!["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"],
            Self::Png => vec!["-c:v", "png"],
            Self::Webp => vec!["-c:v", "libwebp", "-quality", "92"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StillOptions {
    pub width: u32,
    pub height: u32,
    pub format: StillFormat,
}

pub fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let bad = || "The size must look like 1080x1920.".to_owned();
    let (w, h) = s.trim().to_ascii_lowercase().split_once('x').map(|(w, h)| (w.to_owned(), h.to_owned())).ok_or_else(bad)?;
    let num = |t: &str| -> Result<u32, String> {
        if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        Ok(t.parse::<u64>().map_err(|_| bad())?.min(u32::MAX as u64) as u32)
    };
    Ok((num(&w)?, num(&h)?))
}

impl StillOptions {
    /// Defaults 1080x1920 JPEG; any size within `MIN_SIDE..=MAX_SIDE` per side.
    pub fn resolve(size: Option<(u64, u64)>, format: Option<&str>) -> Result<Self, String> {
        let (width, height) = size.unwrap_or((DEFAULT_WIDTH as u64, DEFAULT_HEIGHT as u64));
        let ok = |v: u64| (MIN_SIDE as u64..=MAX_SIDE as u64).contains(&v);
        if !ok(width) || !ok(height) {
            return Err(format!("The size must be between {MIN_SIDE} and {MAX_SIDE} pixels per side."));
        }
        let format = match format {
            Some(f) => StillFormat::parse(f)?,
            None => StillFormat::Jpeg,
        };
        Ok(Self { width: width as u32, height: height as u32, format })
    }
}

/// A file stem from free text: lowercase words joined by dashes.
pub fn file_stem(text: &str, fallback: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect();
    let s: String = words.join("-").chars().take(48).collect();
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() { fallback.to_owned() } else { s }
}

/// `<dir>/<stem>.<ext>`, or `<stem>-2.<ext>`… when taken (the library suffix rule).
pub fn output_path(dir: &Path, stem: &str, format: StillFormat) -> PathBuf {
    crate::media_folders::free_name(dir, std::ffi::OsStr::new(&format!("{stem}.{}", format.ext())))
}

/// Rows and columns for `count` photos on a `width`x`height` canvas: the grid
/// whose cells are closest to square, wasting as few cells as possible.
/// Returns `(columns, rows)`.
pub fn grid_dims(count: usize, width: u32, height: u32) -> (usize, usize) {
    let count = count.max(1);
    let mut best = (1, count, f64::MAX);
    for cols in 1..=count {
        let rows = count.div_ceil(cols);
        let empty = (cols * rows - count) as f64;
        let aspect = (width as f64 / cols as f64) / (height as f64 / rows as f64);
        let score = aspect.ln().abs() + 0.35 * empty;
        if score < best.2 {
            best = (cols, rows, score);
        }
    }
    (best.0, best.1)
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridStyle {
    pub gap: u32,
    pub background: String,
    /// `top`, `center`, `bottom` or `none`.
    pub text: String,
}

impl Default for GridStyle {
    fn default() -> Self {
        Self { gap: 12, background: "#0b0610".into(), text: "bottom".into() }
    }
}

/// HTML laying out `count` photos in a grid, with placeholders.
pub fn grid_html(count: usize, width: u32, height: u32, style: &GridStyle) -> Result<String, String> {
    if !(1..=MAX_SLOTS).contains(&count) {
        return Err(format!("A photo template holds 1-{MAX_SLOTS} photos."));
    }
    if style.gap > 200 {
        return Err("The gap must be at most 200 pixels.".into());
    }
    if style.background.is_empty() || style.background.len() > 40 || !style.background.chars().all(|c| c.is_ascii_alphanumeric() || "#(),.% ".contains(c)) {
        return Err("The background must be a plain CSS color such as #0b0610.".into());
    }
    let place = match style.text.as_str() {
        "top" => Some("top: 8%"),
        "center" => Some("top: 50%; transform: translateY(-50%)"),
        "bottom" => Some("bottom: 8%"),
        "none" => None,
        _ => return Err("The text position must be top, center, bottom or none.".into()),
    };
    let (cols, rows) = grid_dims(count, width, height);
    let mut cells = String::new();
    for n in 1..=count {
        cells.push_str(&format!("<img class=\"cell\" src=\"{{{{photo{n}}}}}\" alt=\"\">\n"));
    }
    let text = place.map(|p| format!("{{{{#text}}}}<div class=\"text\" style=\"{p}\">{{{{text}}}}</div>{{{{/text}}}}\n")).unwrap_or_default();
    Ok(format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width={{{{width}}}}, height={{{{height}}}}">
<title>Pusher photo grid</title>
<style>
html, body {{ margin: 0; overflow: hidden; background: {bg}; }}
#root {{ position: relative; width: {{{{width}}}}px; height: {{{{height}}}}px; font-family: sans-serif; background: {bg}; }}
.grid {{ position: absolute; inset: 0; display: grid; grid-template-columns: repeat({cols}, 1fr); grid-template-rows: repeat({rows}, 1fr); gap: {gap}px; padding: {gap}px; box-sizing: border-box; }}
.cell {{ width: 100%; height: 100%; min-width: 0; min-height: 0; object-fit: cover; border-radius: 12px; }}
.text {{ position: absolute; left: 6%; right: 6%; box-sizing: border-box; padding: 28px 40px; border-radius: 32px; background: rgba(8, 4, 12, 0.78); color: #fff; text-align: center; font-weight: 800; font-size: 64px; line-height: 1.12; }}
</style>
</head>
<body>
<div id="root" data-composition-id="main" data-start="0" data-duration="1" data-width="{{{{width}}}}" data-height="{{{{height}}}}" data-no-timeline>
<div class="grid">
{cells}</div>
{text}</div>
</body>
</html>
"#,
        bg = style.background,
        gap = style.gap,
    ))
}

/// Every `{{photoN}}` for N in 1..=count must be in the HTML.
pub fn check_slots(html: &str, count: usize) -> Result<(), String> {
    if !(1..=MAX_SLOTS).contains(&count) {
        return Err(format!("A photo template holds 1-{MAX_SLOTS} photos."));
    }
    for n in 1..=count {
        if !html.contains(&format!("{{{{photo{n}}}}}")) {
            return Err(format!("The HTML has no {{{{photo{n}}}}} slot."));
        }
    }
    Ok(())
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Fill the placeholders. `assets[i]` is the page-relative path of photo `i + 1`.
pub fn fill(html: &str, assets: &[String], text: Option<&str>, width: u32, height: u32) -> String {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    let mut out = String::new();
    let mut rest = html;
    // `{{#text}}…{{/text}}` stays only when there is text.
    while let Some(start) = rest.find("{{#text}}") {
        out.push_str(&rest[..start]);
        let after = &rest[start + "{{#text}}".len()..];
        match after.find("{{/text}}") {
            Some(end) => {
                if text.is_some() {
                    out.push_str(&after[..end]);
                }
                rest = &after[end + "{{/text}}".len()..];
            }
            None => {
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let mut out = out.replace("{{width}}", &width.to_string()).replace("{{height}}", &height.to_string());
    for (i, a) in assets.iter().enumerate() {
        out = out.replace(&format!("{{{{photo{}}}}}", i + 1), &escape(a));
    }
    out.replace("{{text}}", &escape(text.unwrap_or("")))
}

/// Collapse whitespace and cut to `MAX_TEXT_CHARS`; `None` when nothing is left.
pub fn clean_text(text: &str) -> Option<String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return None;
    }
    Some(if t.chars().count() <= MAX_TEXT_CHARS { t } else { format!("{}…", t.chars().take(MAX_TEXT_CHARS - 1).collect::<String>().trim_end()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_parse_with_aliases_and_name_their_extension() {
        assert_eq!(StillFormat::parse("JPG"), Ok(StillFormat::Jpeg));
        assert_eq!(StillFormat::parse("jpeg").unwrap().ext(), "jpg");
        assert_eq!(StillFormat::parse(" png ").unwrap().ext(), "png");
        assert_eq!(StillFormat::parse("webp").unwrap().ext(), "webp");
        assert_eq!(StillFormat::parse("gif").unwrap_err(), "The file type must be jpeg, png or webp.");
        assert!(StillFormat::Webp.ffmpeg_args().contains(&"libwebp"));
    }

    #[test]
    fn defaults_are_a_1080x1920_jpeg_and_any_size_within_bounds_is_accepted() {
        let d = StillOptions::resolve(None, None).unwrap();
        assert_eq!((d.width, d.height, d.format), (1080, 1920, StillFormat::Jpeg));
        let o = StillOptions::resolve(Some((1080, 1080)), Some("png")).unwrap();
        assert_eq!((o.width, o.height, o.format), (1080, 1080, StillFormat::Png));
        assert!(StillOptions::resolve(Some((64, 4096)), None).is_ok());
        for bad in [(63, 100), (100, 63), (4097, 100), (100, 4097), (0, 0)] {
            assert_eq!(StillOptions::resolve(Some(bad), None).unwrap_err(), format!("The size must be between {MIN_SIDE} and {MAX_SIDE} pixels per side."), "{bad:?}");
        }
        assert!(StillOptions::resolve(None, Some("tiff")).is_err());
    }

    #[test]
    fn sizes_read_as_width_x_height() {
        assert_eq!(parse_size("1080x1350"), Ok((1080, 1350)));
        assert_eq!(parse_size(" 1920X1080 "), Ok((1920, 1080)));
        for bad in ["1080", "axb", "1080x", "x10", "-5x10", "10x10x10", ""] {
            assert_eq!(parse_size(bad).unwrap_err(), "The size must look like 1080x1920.", "{bad:?}");
        }
    }

    #[test]
    fn stems_are_short_lowercase_ascii_words_with_a_fallback() {
        assert_eq!(file_stem("Fitness Grid — Día 1!", "still"), "fitness-grid-da-1");
        assert_eq!(file_stem("   ", "still"), "still");
        assert_eq!(file_stem("日本語", "still"), "still");
        assert!(file_stem(&"word ".repeat(40), "still").len() <= 48);
    }

    #[test]
    fn output_names_follow_the_suffix_rule() {
        let dir = std::env::temp_dir().join(format!("pusher-still-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(output_path(&dir, "grid", StillFormat::Jpeg), dir.join("grid.jpg"));
        std::fs::write(dir.join("grid.jpg"), b"x").unwrap();
        assert_eq!(output_path(&dir, "grid", StillFormat::Jpeg), dir.join("grid-2.jpg"));
        std::fs::write(dir.join("grid-2.jpg"), b"x").unwrap();
        assert_eq!(output_path(&dir, "grid", StillFormat::Jpeg), dir.join("grid-3.jpg"));
        assert_eq!(output_path(&dir, "grid", StillFormat::Png), dir.join("grid.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn six_photos_on_a_vertical_canvas_make_two_columns_of_three_rows() {
        assert_eq!(grid_dims(6, 1080, 1920), (2, 3));
        assert_eq!(grid_dims(6, 1920, 1080), (3, 2));
        assert_eq!(grid_dims(1, 1080, 1920), (1, 1));
        assert_eq!(grid_dims(4, 1080, 1080), (2, 2));
        let (c, r) = grid_dims(5, 1080, 1920);
        assert!(c * r >= 5 && c * r <= 6);
    }

    #[test]
    fn the_grid_html_has_one_slot_per_photo_and_a_text_section() {
        let html = grid_html(6, 1080, 1920, &GridStyle::default()).unwrap();
        for n in 1..=6 {
            assert!(html.contains(&format!("{{{{photo{n}}}}}")), "slot {n}");
        }
        assert!(!html.contains("{{photo7}}"));
        assert!(html.contains("{{#text}}") && html.contains("{{/text}}") && html.contains("grid-template-columns: repeat(2, 1fr)"));
        assert!(check_slots(&html, 6).is_ok());
        let none = grid_html(2, 100, 100, &GridStyle { text: "none".into(), ..GridStyle::default() }).unwrap();
        assert!(!none.contains("{{#text}}"));
        assert!(grid_html(0, 100, 100, &GridStyle::default()).is_err());
        assert!(grid_html(MAX_SLOTS + 1, 100, 100, &GridStyle::default()).is_err());
        assert!(grid_html(2, 100, 100, &GridStyle { text: "left".into(), ..GridStyle::default() }).unwrap_err().contains("top, center, bottom or none"));
        assert!(grid_html(2, 100, 100, &GridStyle { background: "red;}</style><script>".into(), ..GridStyle::default() }).is_err(), "no markup through the background");
    }

    #[test]
    fn custom_html_must_lay_out_every_slot() {
        assert!(check_slots("<img src='{{photo1}}'><img src='{{photo2}}'>", 2).is_ok());
        assert_eq!(check_slots("<img src='{{photo1}}'>", 2).unwrap_err(), "The HTML has no {{photo2}} slot.");
        assert!(check_slots("x", 0).is_err());
        assert!(check_slots("x", MAX_SLOTS + 1).is_err());
    }

    #[test]
    fn filling_escapes_text_keeps_slots_in_order_and_drops_an_empty_text_section() {
        let html = "<i>{{width}}x{{height}}</i><img src=\"{{photo1}}\"><img src=\"{{photo10}}\">{{#text}}<p>{{text}}</p>{{/text}}";
        let assets: Vec<String> = (1..=10).map(|n| format!("assets/photo-{n}.jpg")).collect();
        let out = fill(html, &assets, Some("Go <b>hard</b> & \"win\""), 1080, 1920);
        assert!(out.contains("<i>1080x1920</i>") && out.contains("src=\"assets/photo-1.jpg\"") && out.contains("src=\"assets/photo-10.jpg\""), "{out}");
        assert!(out.contains("<p>Go &lt;b&gt;hard&lt;/b&gt; &amp; &quot;win&quot;</p>"), "{out}");
        assert!(!out.contains("{{"));
        for empty in [None, Some("   ")] {
            let out = fill(html, &assets, empty, 1080, 1920);
            assert!(!out.contains("<p>") && !out.contains("{{"), "{out}");
        }
    }

    #[test]
    fn text_is_collapsed_and_capped() {
        assert_eq!(clean_text("  keep   going \n now ").as_deref(), Some("keep going now"));
        assert_eq!(clean_text("  \n "), None);
        let long = clean_text(&"word ".repeat(100)).unwrap();
        assert!(long.chars().count() <= MAX_TEXT_CHARS && long.ends_with('…'));
    }
}
