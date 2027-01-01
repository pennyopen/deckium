// SPDX-License-Identifier: MPL-2.0
use crate::action::Action;
use crate::config::{Button, KEYS, Panel};
use ab_glyph::{Font, FontRef};
use anyhow::{Result, ensure};
use elgato_streamdeck::{images::convert_image, info::Kind};
use image::{DynamicImage, Rgb, RgbImage};
use imageproc::drawing::{draw_text_mut, text_size};

type VideoKeys = [Option<(Option<crate::action::Control>, KeyImages)>; KEYS];
type KeyImages = [Vec<u8>; 2];
pub const SPINNER_FRAMES: usize = 12;

struct Shortcut {
    images: KeyImages,
    spinner: Vec<Vec<u8>>,
}

pub struct Renderer {
    pub font: FontRef<'static>,
    // Encoded in device orientation, ready for write_image.
    pages: Vec<[[Vec<u8>; 2]; KEYS]>,
    badges: Vec<[Option<KeyImages>; KEYS]>,
    blank: Vec<u8>,
    video: Vec<VideoKeys>,
    portrait_spinner: Vec<Vec<u8>>,
    idle: Vec<[Option<Shortcut>; KEYS]>,
    paused: Vec<[Option<KeyImages>; KEYS]>,
    toggles: Vec<[bool; KEYS]>,
}

impl Renderer {
    pub fn new(panels: &[Panel]) -> Result<Self> {
        let font = FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let (w, h) = Kind::Neo.key_image_format().size;
        let blank = convert_image(Kind::Neo, DynamicImage::new_rgb8(w as u32, h as u32))?;
        let mut badges = Vec::new();
        let mut pages = Vec::new();
        let mut video = Vec::new();
        let mut idle = Vec::new();
        let mut paused = Vec::new();
        for panel in panels {
            let mut badge: [Option<KeyImages>; KEYS] = Default::default();
            let mut keys: [[Vec<u8>; 2]; KEYS] = Default::default();
            let mut resume: [Option<KeyImages>; KEYS] = Default::default();
            let mut shortcuts: [Option<Shortcut>; KEYS] = Default::default();
            let mut video_keys = std::array::from_fn(|_| None);
            for b in &panel.buttons {
                use crate::action::Control;
                let alternate = match b.action {
                    Action::Media {
                        control: Control::Previous,
                    } => Some((Some(Control::Previous), "−10", "Back")),
                    Action::Media {
                        control: Control::Next,
                    } => Some((Some(Control::Next), "+30", "Forward")),
                    Action::Media {
                        control: Control::PlayPause,
                    } => Some((Some(Control::PlayPause), "▶ Ⅱ", "Play/Pause")),
                    Action::ToggleLyrics {} => Some((None, "CC", "Subtitles")),
                    _ => None,
                };
                if let Some((kind, icon, label)) = alternate {
                    let key = Button {
                        position: b.position,
                        label: label.into(),
                        icon: Some(icon.into()),
                        background: b.background,
                        action: Action::Blank {},
                        idle: None,
                    };
                    video_keys[b.position] = Some((
                        kind,
                        [
                            button(&font, &key, false, false)?,
                            button(&font, &key, true, false)?,
                        ],
                    ));
                }
                if let Some(action) = &b.idle {
                    shortcuts[b.position] = Some(match action {
                        Action::OpenSidra {} => {
                            shortcut(include_bytes!("../assets/icons/applemusic.png"))?
                        }
                        Action::SidraPlaylist { .. } => {
                            shortcut(include_bytes!("../assets/icons/katrudienu.webp"))?
                        }
                        Action::Blank {} => Shortcut {
                            images: [blank.clone(), blank.clone()],
                            spinner: vec![],
                        },
                        _ => anyhow::bail!("Invalid idle shortcut"),
                    });
                }
                if let Some(icon) = &b.icon {
                    ensure!(
                        !icon.trim().is_empty() && icon.chars().all(|c| font.glyph_id(c).0 != 0),
                        "{} key {} unsupported icon {icon}",
                        panel.name,
                        b.position
                    );
                }
                if matches!(b.action, Action::OpenSystem {} | Action::OpenUpdates {}) {
                    let marked = Button {
                        position: b.position,
                        label: b.label.clone(),
                        icon: Some("↑ !".into()),
                        background: [195, 83, 23],
                        action: Action::Blank {},
                        idle: None,
                    };
                    badge[b.position] = Some([
                        button(&font, &marked, false, false)?,
                        button(&font, &marked, true, false)?,
                    ]);
                }
                keys[b.position] = [
                    button(&font, b, false, false)?,
                    button(&font, b, true, false)?,
                ];
                if matches!(
                    b.action,
                    Action::Media {
                        control: crate::action::Control::PlayPause
                    }
                ) {
                    resume[b.position] = Some([
                        button(&font, b, false, true)?,
                        button(&font, b, true, true)?,
                    ]);
                }
            }
            video.push(video_keys);
            badges.push(badge);
            pages.push(keys);
            paused.push(resume);
            idle.push(shortcuts);
        }
        let toggles = panels
            .iter()
            .map(|panel| {
                let mut keys = [false; KEYS];
                for b in &panel.buttons {
                    keys[b.position] = matches!(b.action, crate::action::Action::ToggleLyrics {});
                }
                keys
            })
            .collect();
        Ok(Self {
            font,
            badges,
            pages,
            video,
            blank,
            portrait_spinner: spinner_frames(&RgbImage::new(w as u32, h as u32))?,
            toggles,
            idle,
            paused,
        })
    }

    pub fn state_key(&self, state: crate::engine::State, key: usize) -> &[u8] {
        if state.available
            && let Some(images) = &self.badges[state.page][key]
        {
            return &images[state.held[key] as usize];
        }
        if let Some(controls) = state.video
            && let Some((kind, images)) = &self.video[state.page][key]
        {
            use crate::action::Control;
            let enabled = match kind {
                Some(Control::PlayPause) => controls.remote,
                Some(_) => controls.seek,
                None => controls.subtitle.is_some(),
            };
            if !enabled {
                return &self.blank;
            }
            if !matches!(kind, Some(Control::PlayPause)) {
                return &images[state.held[key] as usize];
            }
        }
        if let Some(index) = state.loading[key] {
            if state.status != crate::media::Status::Idle {
                return &self.portrait_spinner[index];
            }
            if let Some(shortcut) = &self.idle[state.page][key]
                && let Some(frame) = shortcut.spinner.get(index)
            {
                return frame;
            }
        }
        let alternate = match state.status {
            crate::media::Status::Idle => self.idle[state.page][key]
                .as_ref()
                .map(|shortcut| &shortcut.images),
            crate::media::Status::Paused => self.paused[state.page][key].as_ref(),
            crate::media::Status::Playing => None,
        };
        if let Some(images) = alternate {
            return &images[state.held[key] as usize];
        }
        self.key(
            state.page,
            key,
            state.held[key] || (state.lyrics && self.toggles[state.page][key]),
        )
    }

    pub fn key(&self, page: usize, key: usize, pressed: bool) -> &[u8] {
        let data = &self.pages[page][key][pressed as usize];
        if data.is_empty() { &self.blank } else { data }
    }
}

fn shortcut(bytes: &[u8]) -> Result<Shortcut> {
    let (w, h) = Kind::Neo.key_image_format().size;
    let mut image = image::load_from_memory(bytes)?
        .resize_to_fill(w as u32, h as u32, image::imageops::FilterType::Lanczos3)
        .into_rgba8();
    for p in image.pixels_mut() {
        let alpha = u16::from(p[3]);
        for c in &mut p.0[..3] {
            *c = (u16::from(*c) * alpha / 255) as u8;
        }
        p[3] = 255;
    }
    let normal = DynamicImage::ImageRgba8(image).into_rgb8();
    let dark = darken(&normal);
    let spinner = spinner_frames(&dark)?;
    Ok(Shortcut {
        images: [
            convert_image(Kind::Neo, DynamicImage::ImageRgb8(normal))?,
            convert_image(Kind::Neo, DynamicImage::ImageRgb8(dark))?,
        ],
        spinner,
    })
}

fn spinner_frames(dark: &RgbImage) -> Result<Vec<Vec<u8>>> {
    let (w, h) = dark.dimensions();
    let mut spinner = Vec::with_capacity(SPINNER_FRAMES);
    for step in 0..SPINNER_FRAMES {
        let mut frame = dark.clone();
        for dot in 0..SPINNER_FRAMES {
            let angle = std::f32::consts::TAU * dot as f32 / SPINNER_FRAMES as f32;
            let x = w as f32 / 2. + angle.sin() * 20.;
            let y = h as f32 / 2. - angle.cos() * 20.;
            let age = (step + SPINNER_FRAMES - dot) % SPINNER_FRAMES;
            let brightness = 255 - 16 * age as u8;
            imageproc::drawing::draw_filled_circle_mut(
                &mut frame,
                (x.round() as i32, y.round() as i32),
                4,
                Rgb([brightness; 3]),
            );
        }
        spinner.push(convert_image(Kind::Neo, DynamicImage::ImageRgb8(frame))?);
    }
    Ok(spinner)
}

fn darken(original: &RgbImage) -> RgbImage {
    let mut image = original.clone();
    for channel in image.as_mut() {
        *channel /= 3;
    }
    image
}

pub fn read_more(font: &FontRef, portrait: &RgbImage) -> RgbImage {
    let mut image = darken(portrait);
    for (text, scale, y) in [("↗", 52., 4), ("Read more", 18., 65)] {
        let x = (image.width() as i32 - text_size(scale, font, text).0 as i32) / 2;
        draw_text_mut(&mut image, Rgb([255; 3]), x, y, scale, font, text);
    }
    image
}

pub fn fit(font: &FontRef, text: &str, size: f32, width: u32) -> f32 {
    size * (width as f32 / text_size(size, font, text).0.max(1) as f32).min(1.0)
}

fn button(font: &FontRef, b: &Button, pressed: bool, resume: bool) -> Result<Vec<u8>> {
    let (w, h) = Kind::Neo.key_image_format().size;
    let (w, h) = (w as u32, h as u32);
    let bg = if pressed {
        [245, 248, 255]
    } else if resume {
        [255, 187, 62]
    } else {
        b.background
    };
    let [r, g, bg_blue] = bg.map(u32::from);
    let fg = if 299 * r + 587 * g + 114 * bg_blue > 145000 {
        [12, 14, 18]
    } else {
        [255; 3]
    };
    let mut image = RgbImage::from_pixel(w, h, Rgb(bg));
    let mut center = |text: &str, size: f32, y: u32| {
        let scale = fit(font, text, size, w - 8);
        let width = text_size(scale, font, text).0;
        draw_text_mut(
            &mut image,
            Rgb(fg),
            ((w.saturating_sub(width)) / 2) as i32,
            y as i32 - (scale / 2.) as i32,
            scale,
            font,
            text,
        );
    };
    if resume {
        center("▶", 46., h * 3 / 8);
        center("Play", 19., h * 3 / 4);
    } else if let Some(icon) = &b.icon {
        center(icon, 46., h * 3 / 8);
        center(&b.label, 19., h * 3 / 4);
    } else {
        center(&b.label, 22., h / 2);
    }
    Ok(convert_image(Kind::Neo, DynamicImage::ImageRgb8(image))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_configured_keys_have_distinct_pressed_images() {
        let panels = crate::config::load(None).unwrap();
        let renderer = Renderer::new(&panels).unwrap();
        for (page, panel) in panels.iter().enumerate() {
            for key in 0..KEYS {
                let image = renderer.key(page, key, false);
                if panel.buttons.iter().any(|b| b.position == key) {
                    assert_ne!(image, renderer.key(page, key, true));
                } else {
                    assert_eq!(image, renderer.blank);
                    assert_eq!(image, renderer.key(page, key, true));
                }
                let decoded = image::load_from_memory(image).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (96, 96));
            }
        }
    }
}
