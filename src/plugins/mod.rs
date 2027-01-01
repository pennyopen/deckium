// SPDX-License-Identifier: MPL-2.0
//! Focus-aware app integrations. Plugins supply a display model, never HID events.
pub(crate) mod catalog;
mod companion;
mod kde;
mod konsole;
mod runtime;
mod symbol;
mod t3code;
mod updates;

use crate::config::KEYS;
use ab_glyph::FontRef;
use anyhow::{Context, Result};
use elgato_streamdeck::{
    images::{convert_image, convert_image_with_format},
    info::Kind,
};
use image::{DynamicImage, Rgb, RgbImage};
use imageproc::{
    drawing::{draw_filled_rect_mut, draw_text_mut, text_size},
    rect::Rect,
};
use std::{
    sync::{Weak, mpsc},
    thread,
};

trait Plugin {
    fn dashboard(&mut self) -> Dashboard;
    fn press(&mut self, key: usize);
}

struct Registration {
    ids: Vec<String>,
    start: Box<dyn Fn(Weak<()>) -> Box<dyn Plugin> + Send>,
}

fn identify(plugins: &[Registration], ids: &[String; 3]) -> Option<usize> {
    plugins.iter().position(|p| {
        ids.iter()
            .any(|id| p.ids.iter().any(|known| known.eq_ignore_ascii_case(id)))
    })
}

#[derive(Clone, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Tile {
    label: String,
    value: String,
    accent: [u8; 3],
    #[serde(default)]
    selected: bool,
    gauge: Option<u8>,
    symbol: Option<symbol::Symbol>,
    // Host-only text below the value, inside the progress bar if present.
    #[serde(skip)]
    caption: Option<String>,
    #[serde(skip)]
    provider: Option<Provider>,
}

#[derive(Clone, Copy, PartialEq)]
enum Provider {
    Codex,
    Claude,
    Antigravity,
    Copilot,
}

impl Provider {
    fn icon(self) -> &'static image::RgbaImage {
        macro_rules! icon {
            ($name:literal) => {{
                static IMAGE: std::sync::LazyLock<image::RgbaImage> =
                    std::sync::LazyLock::new(|| {
                        image::load_from_memory(include_bytes!(concat!(
                            "../../assets/icons/",
                            $name,
                            ".png"
                        )))
                        .expect("embedded provider icon")
                        .into_rgba8()
                    });
                &IMAGE
            }};
        }
        match self {
            Self::Codex => icon!("codex"),
            Self::Claude => icon!("claude"),
            Self::Copilot => icon!("copilot"),
            Self::Antigravity => icon!("antigravity"),
        }
    }
}

#[derive(Clone, PartialEq, Default)]
struct Dashboard {
    icon: Option<Provider>,
    keys: [Option<Tile>; KEYS],
    heading: String,
    detail: String,
}

impl Dashboard {
    fn message(heading: &str, detail: &str) -> Self {
        Self {
            heading: heading.into(),
            detail: detail.into(),
            ..Self::default()
        }
    }
}

type FocusEvent = ([String; 3], Weak<()>);

pub struct Host {
    plugins: Vec<Registration>,
    catalog: Option<mpsc::Receiver<Vec<Registration>>>,
    focus: Option<mpsc::Receiver<FocusEvent>>,
    _stop: Option<mpsc::Sender<()>>,
    active: Option<(usize, Box<dyn Plugin>)>,
    fallback: String,
    last: Option<Dashboard>,
}

impl Host {
    pub fn start() -> Self {
        let (tx, focus) = mpsc::channel();
        let (stop, done) = mpsc::channel();
        let (ready, catalog) = mpsc::channel();
        thread::spawn(move || {
            // Complete discovery before subscribing, so even the initial focus
            // event sees the full catalog without blocking the HID loop.
            let plugins = catalog::root()
                .map(|root| catalog::registrations(&root))
                .unwrap_or_default();
            if ready.send(plugins).is_err() {
                return;
            }
            let mut t3 = t3code::Focus::default();
            if let Err(e) = crate::kwin::watch_focus(
                move |ids| {
                    let guard = t3.update(&ids);
                    let _ = tx.send((ids, guard));
                },
                done,
            ) {
                eprintln!("Apps focus tracking: {e:#}");
            }
        });
        Self {
            plugins: vec![],
            catalog: Some(catalog),
            focus: Some(focus),
            _stop: Some(stop),
            active: None,
            fallback: "Checking focus…".into(),
            last: None,
        }
    }

    pub fn manager(updater: Option<crate::update::Updates>) -> Self {
        Self {
            plugins: vec![],
            catalog: None,
            focus: None,
            _stop: None,
            active: Some((
                0,
                match updater {
                    Some(u) => updates::panel(u),
                    None => catalog::manager(),
                },
            )),
            fallback: String::new(),
            last: None,
        }
    }

    fn update_focus(&mut self) -> bool {
        let Some(focus) = &self.focus else {
            return false;
        };
        if let Some(catalog) = &self.catalog {
            match catalog.try_recv() {
                Ok(registrations) => self.plugins.extend(registrations),
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => (),
            }
            self.catalog = None;
        }
        let mut changed = false;
        loop {
            let (ids, guard) = match focus.try_recv() {
                Ok(ids) => ids,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.fallback = "Focus unavailable".into();
                    return self.active.take().is_some() || changed;
                }
            };
            let index = identify(&self.plugins, &ids);
            if index != self.active.as_ref().map(|(i, _)| *i) {
                self.active = index.map(|i| (i, (self.plugins[i].start)(guard)));
                changed = true;
            }
            self.fallback = ids
                .into_iter()
                .find(|id| !id.is_empty())
                .unwrap_or_else(|| "Desktop".into());
        }
        changed
    }

    pub fn press(&mut self, key: usize) {
        // Never dispatch an event to a plugin whose keys haven't appeared yet.
        if self.update_focus() {
            self.last = None;
            return;
        }
        if self.last.as_ref().is_some_and(|d| d.keys[key].is_some())
            && let Some((_, plugin)) = &mut self.active
        {
            plugin.press(key);
        }
    }

    pub fn draw(
        &mut self,
        font: &FontRef,
        mut write: impl FnMut(Option<u8>, &[u8]) -> Result<()>,
    ) -> Result<bool> {
        self.update_focus();
        let dashboard = match &mut self.active {
            Some((_, plugin)) => plugin.dashboard(),
            None => Dashboard::message("Apps", &self.fallback),
        };
        let mut changed = false;
        for (i, key) in dashboard.keys.iter().enumerate() {
            if self.last.as_ref().is_none_or(|old| old.keys[i] != *key) {
                write(Some(i as u8), &tile(font, key.as_ref())?)?;
                changed = true;
            }
        }
        if self.last.as_ref().is_none_or(|old| {
            old.heading != dashboard.heading
                || old.detail != dashboard.detail
                || old.icon != dashboard.icon
        }) {
            write(None, &bar(font, &dashboard)?)?;
            changed = true;
        }
        self.last = Some(dashboard);
        Ok(changed)
    }
}

fn tile(font: &FontRef, key: Option<&Tile>) -> Result<Vec<u8>> {
    let (w, h) = Kind::Neo.key_image_format().size;
    let (w, h) = (w as u32, h as u32);
    let mut image = RgbImage::new(w, h);
    if let Some(key) = key {
        let accent = Rgb(key.accent);
        let bg = if key.selected {
            key.accent.map(|n| n / 3)
        } else {
            [16, 23, 34]
        };
        draw_filled_rect_mut(&mut image, Rect::at(0, 0).of_size(w, h), Rgb(bg));
        if key.selected {
            draw_filled_rect_mut(&mut image, Rect::at(0, 0).of_size(w, 4), accent);
        }
        let lines = if let Some(symbol) = key.symbol {
            symbol.draw(&mut image, font, key);
            [(key.label.as_str(), 9, 19., accent), ("", 0, 0., accent)]
        } else if let Some(provider) = key.provider {
            let icon = provider.icon();
            draw_icon(&mut image, icon, (w - icon.width()) / 2);
            [
                (key.label.as_str(), 2, 20., accent),
                (key.value.as_str(), 69, 25., Rgb([255; 3])),
            ]
        } else if key.caption.is_some() && key.gauge.is_none() {
            [
                (key.label.as_str(), 5, 19., accent),
                (key.value.as_str(), 24, 40., Rgb([255; 3])),
            ]
        } else if key.caption.is_some() {
            [
                (key.label.as_str(), 6, 18., accent),
                (key.value.as_str(), 26, 34., Rgb([255; 3])),
            ]
        } else {
            [
                (key.label.as_str(), 13, 18., accent),
                (key.value.as_str(), 38, 31., Rgb([250; 3])),
            ]
        };
        let footer = key
            .caption
            .as_deref()
            .filter(|_| key.gauge.is_none())
            .map(|text| (text, 67, 22., Rgb([255; 3])));
        for (text, y, size, color) in lines.into_iter().chain(footer) {
            let size = crate::renderer::fit(font, text, size, w - 8);
            let x = (w as i32 - text_size(size, font, text).0 as i32) / 2;
            draw_text_mut(&mut image, color, x, y, size, font, text);
        }
        if let Some(percent) = key.gauge {
            let (x, y, height) = if key.caption.is_some() {
                (4, 64, 26)
            } else {
                (10, 79, 5)
            };
            let bar = w - 2 * x;
            let rect = |width| Rect::at(x as i32, y).of_size(width, height);
            draw_filled_rect_mut(&mut image, rect(bar), Rgb([48, 61, 73]));
            let fill = bar * u32::from(percent.min(100)) / 100;
            if let Some(text) = &key.caption {
                // Darken the fill under the white countdown, retaining a bright edge.
                if fill > 0 {
                    draw_filled_rect_mut(&mut image, rect(fill), Rgb(key.accent.map(|v| v / 2)));
                    draw_filled_rect_mut(
                        &mut image,
                        Rect::at(x as i32, y + height as i32 - 3).of_size(fill, 3),
                        accent,
                    );
                }
                let size = crate::renderer::fit(font, text, 18., bar - 4);
                let left = (w - text_size(size, font, text).0) / 2;
                draw_text_mut(
                    &mut image,
                    Rgb([255; 3]),
                    left as i32,
                    y + 3,
                    size,
                    font,
                    text,
                );
            } else if fill > 0 {
                draw_filled_rect_mut(&mut image, rect(fill), accent);
            }
        }
    }
    Ok(convert_image(Kind::Neo, DynamicImage::ImageRgb8(image))?)
}

fn draw_icon(image: &mut RgbImage, icon: &image::RgbaImage, x: u32) {
    let y = (image.height() - icon.height()) / 2;
    for (dx, dy, pixel) in icon.enumerate_pixels() {
        let alpha = u16::from(pixel[3]);
        let bg = image.get_pixel_mut(x + dx, y + dy);
        for i in 0..3 {
            bg[i] = ((u16::from(pixel[i]) * alpha + u16::from(bg[i]) * (255 - alpha) + 127) / 255)
                as u8;
        }
    }
}

fn bar(font: &FontRef, d: &Dashboard) -> Result<Vec<u8>> {
    let format = Kind::Neo
        .lcd_image_format()
        .context("Missing Neo LCD format")?;
    let (w, h) = format.size;
    let mut image = RgbImage::from_pixel(w as u32, h as u32, Rgb([12, 14, 18]));
    let left = if let Some(icon) = d.icon {
        draw_icon(&mut image, icon.icon(), 6);
        54
    } else {
        6
    };
    for (text, y, size, color) in [
        (&d.heading, 3, 22., Rgb([255; 3])),
        (&d.detail, 31, 18., Rgb([115, 211, 235])),
    ] {
        let width = w as u32 - left - 6;
        let size = crate::renderer::fit(font, text, size, width).max(15.);
        draw_text_mut(
            &mut image,
            color,
            left as i32,
            y,
            size,
            font,
            &crate::infobar::line(font, text, size, width),
        );
    }
    Ok(convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_proton_and_steam_but_not_launcher_or_similar_names() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = catalog::registrations(dir.path());
        for id in ["Cities2.exe", "steam_app_949230", "steam-949230"] {
            assert_eq!(
                identify(&plugins, &["".into(), id.into(), "".into()]),
                Some(0)
            );
        }
        assert_eq!(
            identify(
                &plugins,
                &[
                    "steam".into(),
                    "Cities2.exe.log".into(),
                    "Paradox Launcher".into()
                ]
            ),
            None
        );
    }
    #[test]
    fn focus_panel_round_trip_restores_empty_keys() {
        let font = FontRef::try_from_slice(include_bytes!("../../assets/font.ttf")).unwrap();
        let (tx, focus) = mpsc::channel();
        let mut host = Host {
            plugins: vec![],
            catalog: None,
            focus: Some(focus),
            _stop: None,
            active: None,
            fallback: "Desktop".into(),
            last: None,
        };
        let draw = |host: &mut Host| {
            let mut keys = vec![];
            host.draw(&font, |key, _| {
                keys.push(key);
                Ok(())
            })
            .unwrap();
            keys
        };
        assert_eq!(draw(&mut host).len(), 9);
        assert!(draw(&mut host).is_empty());
        tx.send((["editor".into(), "".into(), "".into()], Weak::new()))
            .unwrap();
        assert_eq!(draw(&mut host), [None]);
        assert_eq!(host.last.unwrap().detail, "editor");
    }
    #[test]
    fn focus_offer_install_and_switch_away() -> Result<()> {
        use std::time::{Duration, Instant};
        let root = tempfile::tempdir()?;
        let font = FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
        let (tx, focus) = mpsc::channel();
        let mut host = Host {
            plugins: catalog::registrations(root.path()),
            catalog: None,
            focus: Some(focus),
            _stop: None,
            active: None,
            fallback: "Desktop".into(),
            last: None,
        };
        let wait = |host: &mut Host, heading: &str| -> Result<()> {
            let start = Instant::now();
            loop {
                host.draw(&font, |_, data| {
                    image::load_from_memory(data)?;
                    Ok(())
                })?;
                if host.last.as_ref().unwrap().heading == heading {
                    return Ok(());
                }
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(3),
                    "Timeout waiting for {heading}"
                );
                thread::sleep(Duration::from_millis(5));
            }
        };
        let dolphin = ["org.kde.dolphin".to_owned(), String::new(), String::new()];
        let other = ["editor".to_owned(), String::new(), String::new()];
        tx.send((dolphin.clone(), Weak::new()))?;
        wait(&mut host, "Plugin available")?;
        tx.send((other.clone(), Weak::new()))?;
        host.press(4);
        wait(&mut host, "Apps")?;
        assert!(!root.path().join("installed/dolphin.json").exists());
        tx.send((dolphin.clone(), Weak::new()))?;
        wait(&mut host, "Plugin available")?;
        host.press(4);
        wait(&mut host, "Dolphin")?;
        assert_eq!(
            host.last.as_ref().unwrap().keys[1].as_ref().unwrap().label,
            "Projects"
        );
        tx.send((other, Weak::new()))?;
        wait(&mut host, "Apps")?;
        assert!(host.last.as_ref().unwrap().keys.iter().all(Option::is_none));
        tx.send((dolphin, Weak::new()))?;
        wait(&mut host, "Dolphin")?;
        Ok(())
    }
}
