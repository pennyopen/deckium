// SPDX-License-Identifier: MPL-2.0
use crate::renderer::fit;
use ab_glyph::FontRef;
use anyhow::{Context, Result};
use elgato_streamdeck::{images::convert_image_with_format, info::Kind};
use image::{DynamicImage, Rgb, RgbImage};
use imageproc::drawing::{draw_text_mut, text_size};
use std::time::{Duration, Instant};

pub fn render(
    font: &FontRef,
    panel: &str,
    page: usize,
    total_pages: usize,
    time: &str,
) -> Result<Vec<u8>> {
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));

    draw_text_mut(
        &mut image,
        Rgb([255, 255, 255]),
        12,
        5,
        fit(font, panel, 22.0, 155),
        font,
        panel,
    );

    draw_text_mut(
        &mut image,
        Rgb([150, 155, 165]),
        12,
        32,
        15.0,
        font,
        &format!("Page {} / {}", page + 1, total_pages),
    );

    draw_text_mut(&mut image, Rgb([255, 255, 255]), 174, 15, 24.0, font, time);

    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

pub(crate) fn line(font: &FontRef, text: &str, size: f32, width: u32) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text_size(size, font, &clean).0 <= width {
        return clean;
    }
    let mut out = String::new();
    for c in clean.chars().take(100) {
        let end = out.len();
        out.push(c);
        if text_size(size, font, &out).0 + text_size(size, font, "…").0 > width {
            out.truncate(end);
            break;
        }
    }
    out.push('…');
    out
}

pub fn next_up(
    font: &FontRef,
    title: &str,
    subtitle: &str,
    cover: Option<&RgbImage>,
    fallback: &str,
) -> Result<Vec<u8>> {
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
    let accent = Rgb([117, 210, 185]);
    draw_text_mut(&mut image, accent, 4, 0, 15., font, "NEXT UP");
    imageproc::drawing::draw_line_segment_mut(
        &mut image,
        (69., 8.),
        (w as f32 - 5., 8.),
        Rgb([45, 75, 74]),
    );
    let side = h as u32 - 18;
    if let Some(art) = cover {
        let thumb = image::imageops::resize(art, side, side, image::imageops::FilterType::Triangle);
        image::imageops::replace(&mut image, &thumb, 3, 17);
    } else {
        draw_text_mut(&mut image, accent, 9, 19, 32., font, fallback);
    }
    let x = side as i32 + 10;
    let width = w as u32 - x as u32 - 4;
    for (text, y, size, color) in [
        (title, 15, 20., Rgb([255; 3])),
        (subtitle, 37, 16., Rgb([165, 195, 205])),
    ] {
        let scale = fit(font, text, size, width).max(size - 3.);
        draw_text_mut(
            &mut image,
            color,
            x,
            y,
            scale,
            font,
            &line(font, text, scale, width),
        );
    }
    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

fn pause_badge(image: &mut RgbImage, x: i32, y: i32) {
    use imageproc::{
        drawing::{draw_filled_circle_mut, draw_filled_rect_mut},
        rect::Rect,
    };
    draw_filled_circle_mut(image, (x, y), 11, Rgb([255, 187, 62]));
    for dx in [-5, 1] {
        draw_filled_rect_mut(
            image,
            Rect::at(x + dx, y - 6).of_size(4, 12),
            Rgb([20, 15, 8]),
        );
    }
}

pub fn lyrics(font: &FontRef, page: &crate::lyrics::Page, paused: bool) -> Result<Vec<u8>> {
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
    let inset = if paused {
        let widest = [&page.top, &page.bottom]
            .into_iter()
            .map(|s| text_size(crate::lyrics::MIN_SIZE, font, s).0)
            .max()
            .unwrap_or(0);
        if widest <= w as u32 - 38 {
            pause_badge(&mut image, 13, 29);
            26
        } else {
            // Keep the original line breaks and minimum size on full-width rows.
            for x in [1, 6] {
                imageproc::drawing::draw_filled_rect_mut(
                    &mut image,
                    imageproc::rect::Rect::at(x, 21).of_size(3, 16),
                    Rgb([255, 187, 62]),
                );
            }
            10
        }
    } else {
        0
    };
    let width = w as u32 - if inset == 10 { 12 } else { 12 + inset };
    let size = |s: &str| fit(font, s, 24., width).max(crate::lyrics::MIN_SIZE);
    let mut scale = size(&page.top);
    let (bottom, bottom_size, color) = if page.preview {
        (
            line(font, &page.bottom, 19., width),
            19.,
            Rgb([150, 155, 165]),
        )
    } else {
        scale = scale.min(size(&page.bottom));
        (page.bottom.clone(), scale, Rgb([255; 3]))
    };
    let top_center = if !page.preview && bottom.is_empty() {
        h as i32 / 2
    } else {
        15
    };
    for (text, scale, center, color) in [
        (&page.top, scale, top_center, Rgb([255; 3])),
        (&bottom, bottom_size, 43, color),
    ] {
        let width = text_size(scale, font, text).0;
        draw_text_mut(
            &mut image,
            color,
            (w as i32 + inset as i32 - width as i32) / 2,
            center - scale as i32 / 2,
            scale,
            font,
            text,
        );
    }
    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

struct Animation {
    frames: crate::motion::Frames,
    started: Instant,
    last: Option<usize>,
}

impl Animation {
    fn index(&self, now: Instant) -> usize {
        let tick =
            now.duration_since(self.started).as_millis() * u128::from(crate::motion::FPS) / 1000;
        (tick % self.frames.len() as u128) as usize
    }
}

fn draw_cover(base: &mut RgbImage, cover: &RgbImage) {
    let side = base.height();
    let thumbnail = image::imageops::thumbnail(cover, side, side);
    image::imageops::replace(base, &thumbnail, 0, 0);
}

pub struct NowPlaying {
    paused_at: Option<Instant>,
    pub portrait: Option<crate::motion::Portrait>,
    pub album_id: Option<u64>,
    still: Option<RgbImage>,
    animation: Option<Animation>,
    base: RgbImage,
    strip: RgbImage,
    width: u32,
    y: i64,
    started: Instant,
    last_offset: Option<u32>,
}

impl NowPlaying {
    pub fn new(font: &FontRef, track: &crate::media::Track, now: Instant) -> Result<Self> {
        let format = Kind::Neo
            .lcd_image_format()
            .context("Missing Neo LCD format")?;
        let (w, h) = format.size;
        let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
        draw_text_mut(&mut image, Rgb([117, 210, 185]), 12, 6, 42., font, "♫");
        let x = h as i32 + 9;
        let width = w as u32 - x as u32 - 5;
        let title = if track.title.is_empty() {
            "Now playing"
        } else {
            &track.title
        };
        let y = if track.artists.is_empty() { 16 } else { 4 };
        // Rasterize once. Each frame only copies the visible part of the title.
        // Bound the cached bitmap even for unusually large player metadata.
        let title: String = title.chars().take(4096).collect();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let strip_width = text_size(22., font, &title).0.max(width);
        let mut strip = RgbImage::from_pixel(strip_width, 27, Rgb([12, 14, 18]));
        draw_text_mut(&mut strip, Rgb([255; 3]), 0, 0, 22., font, &title);
        draw_text_mut(
            &mut image,
            Rgb([165, 195, 205]),
            x,
            31,
            18.,
            font,
            &line(font, &track.artists, 18., width),
        );
        Ok(Self {
            paused_at: None,
            portrait: None,
            album_id: match &track.source {
                Some(crate::motion::Source::Album(url)) => {
                    url.rsplit('/').next().and_then(|id| id.parse().ok())
                }
                _ => None,
            },
            still: None,
            animation: None,
            base: image,
            strip,
            width,
            y,
            started: now,
            last_offset: None,
        })
    }

    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        if paused == self.paused_at.is_some() {
            return;
        }
        if paused {
            self.paused_at = Some(now);
        } else if let Some(start) = self.paused_at.take() {
            let duration = now.duration_since(start);
            self.started += duration;
            if let Some(anim) = &mut self.animation {
                anim.started += duration;
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.last_offset = None;
    }

    pub fn animate(&mut self, frames: crate::motion::Frames, now: Instant) {
        self.animation = Some(Animation {
            frames,
            started: self.paused_at.unwrap_or(now),
            last: None,
        });
    }

    pub fn set_cover(&mut self, cover: &RgbImage) {
        if self.animation.is_some() {
            return;
        }
        draw_cover(&mut self.base, cover);
        self.still = Some(cover.clone());
        self.last_offset = None;
    }

    // The key can advance even when lyrics replace the entire InfoBar.
    pub fn artwork(&self, now: Instant, lyrics: bool) -> Option<&RgbImage> {
        if !lyrics {
            return self.portrait.as_ref().map(|p| &p.image);
        }
        match &self.animation {
            Some(animation) => {
                Some(&animation.frames[animation.index(self.paused_at.unwrap_or(now))])
            }
            None => self.still.as_ref(),
        }
    }

    fn offset(&self, elapsed: Duration) -> u32 {
        let overflow = self.strip.width() - self.width;
        if overflow == 0 {
            return 0;
        }
        // Hold both ends for 1.5 seconds and travel at 20 pixels per second.
        let step = (elapsed.as_millis() / 50) % (60 + u128::from(overflow));
        step.saturating_sub(30).min(u128::from(overflow)) as u32
    }

    pub fn frame(&mut self, now: Instant) -> Result<Option<Vec<u8>>> {
        let now = self.paused_at.unwrap_or(now);
        let offset = self.offset(now.duration_since(self.started));
        let mut art_changed = false;
        if let Some(animation) = &mut self.animation {
            let index = animation.index(now);
            if animation.last != Some(index) {
                draw_cover(&mut self.base, &animation.frames[index]);
                animation.last = Some(index);
                art_changed = true;
            }
        }
        if !art_changed && self.last_offset == Some(offset) {
            return Ok(None);
        }
        let visible =
            image::imageops::crop_imm(&self.strip, offset, 0, self.width, self.strip.height());
        let x = i64::from(self.base.height()) + 9;
        image::imageops::replace(&mut self.base, &*visible, x, self.y);
        let format = Kind::Neo
            .lcd_image_format()
            .context("Missing Neo LCD format")?;
        let mut image = self.base.clone();
        if self.paused_at.is_some() {
            pause_badge(&mut image, 14, 44);
        }
        let data = convert_image_with_format(format, DynamicImage::ImageRgb8(image))?;
        self.last_offset = Some(offset);
        Ok(Some(data))
    }
}

pub fn pairing(font: &FontRef, code: &str) -> Result<Vec<u8>> {
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
    for (text, size, y, color) in [
        ("Jellyfin Quick Connect", 18., 1, Rgb([117, 210, 220])),
        (code, 34., 21, Rgb([255; 3])),
    ] {
        let x = (w as i32 - text_size(size, font, text).0 as i32) / 2;
        draw_text_mut(&mut image, color, x, y, size, font, text);
    }
    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

pub fn video(font: &FontRef, v: &crate::jellyfin::Video) -> Result<Vec<u8>> {
    use imageproc::{drawing::draw_filled_rect_mut, rect::Rect};
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
    let accent = Rgb([91, 204, 245]);
    if let Some(cover) = &v.cover {
        draw_cover(&mut image, cover);
    } else {
        draw_text_mut(&mut image, accent, 13, 7, 40., font, "▶");
    }
    if v.status == crate::media::Status::Paused {
        pause_badge(&mut image, 14, 44);
    }
    let x = h as i32 + 7;
    let width = w as u32 - x as u32 - 4;
    for (text, y, size, color) in [
        (&v.title, 0, 20., Rgb([255; 3])),
        (&v.subtitle, 20, 16., Rgb([184, 202, 218])),
    ] {
        let scale = fit(font, text, size, width).max(size - 3.);
        draw_text_mut(
            &mut image,
            color,
            x,
            y,
            scale,
            font,
            &line(font, text, scale, width),
        );
    }
    let label = if v.duration == 0 {
        "Jellyfin".to_string()
    } else {
        let left = v.duration.saturating_sub(v.position);
        if left < 60 {
            format!("{left}s left")
        } else {
            format!("{}m left", left.div_ceil(60))
        }
    };
    let label_width = text_size(15., font, &label).0;
    let bar = width.saturating_sub(label_width + 8);
    draw_text_mut(
        &mut image,
        accent,
        x + (width - label_width) as i32,
        39,
        15.,
        font,
        &label,
    );
    if let Some(progress) = (v.position.min(v.duration) * u64::from(bar)).checked_div(v.duration) {
        draw_filled_rect_mut(
            &mut image,
            Rect::at(x, 46).of_size(bar, 4),
            Rgb([50, 64, 78]),
        );
        let progress = progress as u32;
        if progress > 0 {
            draw_filled_rect_mut(&mut image, Rect::at(x, 46).of_size(progress, 4), accent);
        }
    }
    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(title: &str, now: Instant) -> NowPlaying {
        let font = FontRef::try_from_slice(include_bytes!("../assets/font.ttf")).unwrap();
        let track = crate::media::Track {
            title: title.into(),
            artists: "Artist".into(),
            ..Default::default()
        };
        NowPlaying::new(&font, &track, now).unwrap()
    }

    #[test]
    fn loops_artwork_without_overwriting_it_with_late_static_art() {
        let start = Instant::now();
        let mut view = view("Short", start);
        let red = RgbImage::from_pixel(58, 58, Rgb([255, 0, 0]));
        let blue = RgbImage::from_pixel(58, 58, Rgb([0, 0, 255]));
        view.animate(vec![red, blue].into(), start);
        let first = view.frame(start).unwrap().unwrap();
        view.set_cover(&RgbImage::new(58, 58));
        assert!(
            view.frame(start + Duration::from_millis(50))
                .unwrap()
                .is_none()
        );
        assert_ne!(
            first,
            view.frame(start + Duration::from_millis(100))
                .unwrap()
                .unwrap()
        );
        assert_eq!(
            first,
            view.frame(start + Duration::from_millis(200))
                .unwrap()
                .unwrap()
        );
    }

    #[test]
    fn pause_freezes_the_cover_and_scroll_then_removes_the_badge() {
        let start = Instant::now();
        let mut view = view("A title long enough to scroll across the display", start);
        let red = RgbImage::from_pixel(96, 96, Rgb([255, 0, 0]));
        let blue = RgbImage::from_pixel(96, 96, Rgb([0, 0, 255]));
        view.animate(vec![red.clone(), blue.clone()].into(), start);
        let playing = view.frame(start).unwrap().unwrap();
        view.set_paused(true, start);
        let paused = view.frame(start).unwrap().unwrap();
        assert_ne!(paused, playing);
        let later = start + Duration::from_millis(5100);
        assert!(view.frame(later).unwrap().is_none());
        assert_eq!(view.artwork(later, true), Some(&red));
        view.set_paused(false, later);
        assert_eq!(view.frame(later).unwrap().unwrap(), playing);
        assert_eq!(
            view.artwork(later + Duration::from_millis(100), true),
            Some(&blue)
        );
    }

    #[test]
    fn short_titles_stay_still() {
        let start = Instant::now();
        let mut view = view("Līga", start);
        assert!(view.frame(start).unwrap().is_some());
        assert!(
            view.frame(start + Duration::from_secs(5))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn scrolls_only_title_and_holds_both_ends() {
        let start = Instant::now();
        let mut view = view("Līga — a long title with a different ending", start);
        let first = view.frame(start).unwrap().unwrap();
        assert!(
            view.frame(start + Duration::from_secs(1))
                .unwrap()
                .is_none()
        );
        let later = start + Duration::from_secs(2);
        let moving = view.frame(later).unwrap().unwrap();
        assert_ne!(first, moving);
        assert_eq!(view.last_offset, Some(10));
        let artists = image::imageops::crop_imm(&view.base, 67, 31, 176, 27).to_image();
        view.set_cover(&RgbImage::new(58, 58));
        assert!(view.frame(later).unwrap().is_some());
        assert_eq!(view.last_offset, Some(10));
        let end = view.strip.width() - view.width;
        let cycle = Duration::from_millis((60 + u64::from(end)) * 50);
        assert_eq!(view.offset(cycle - Duration::from_secs(1)), end);
        assert_eq!(view.offset(cycle), 0);
        view.frame(start + cycle).unwrap();
        assert_eq!(
            artists,
            image::imageops::crop_imm(&view.base, 67, 31, 176, 27).to_image()
        );
    }
}
