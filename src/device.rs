// SPDX-License-Identifier: MPL-2.0
use crate::{
    action::{self, Action},
    config::{KEYS, Panel},
    engine::State,
    infobar,
    media::Status,
    renderer::Renderer,
    wikipedia::Target,
};
use anyhow::{Context, Result};
use chrono::Local;
use elgato_streamdeck::{StreamDeck, images::convert_image, info::Kind, list_devices, new_hidapi};
use image::{DynamicImage, RgbImage};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

pub fn run(
    panels: &[Panel],
    renderer: &Renderer,
    pair: bool,
    probe: bool,
    updater: &crate::update::Updates,
) -> Result<()> {
    let hid = new_hidapi()?;
    let (kind, serial) = list_devices(&hid)
        .into_iter()
        .find(|(kind, _)| matches!(kind, Kind::Neo))
        .context("No Stream Deck Neo detected")?;
    // The crate requires Arc for get_reader. HID access stays on this thread.
    #[allow(clippy::arc_with_non_send_sync)]
    let device = Arc::new(StreamDeck::connect(&hid, kind, &serial)?);
    device.set_brightness(50)?;
    for point in 0..2 {
        device.set_touchpoint_color(point, 100, 100, 100)?;
    }
    if pair {
        let result = crate::jellyfin::pair(|code| {
            device.write_lcd_fill(&infobar::pairing(&renderer.font, code)?)?;
            device.flush()?;
            Ok(())
        });
        device.write_lcd_fill(&infobar::render(
            &renderer.font,
            &panels[0].name,
            0,
            panels.len(),
            &Local::now().format("%H:%M").to_string(),
        )?)?;
        device.flush()?;
        result?;
    }
    let mut jellyfin = crate::jellyfin::Worker::start();
    let mut displayed_video = None;
    let mut music_status = Status::Idle;
    let reader = device.get_reader();
    let media = action::media_worker();
    let mut shortcuts = Shortcuts::default();
    let mut state = State::default();
    let mut player = None;
    let mut previous: Option<State> = None;
    let mut apps = None;
    let mut artwork_key = ArtworkKey::default();
    let mut motion = crate::motion::Worker::start();
    let spinner_epoch = Instant::now();
    let mut lyrics = crate::lyrics::Lyrics::start(renderer.font.clone());
    let mut displayed: Option<crate::lyrics::Page> = None;
    let mut next_up = crate::next_up::NextUp::start();
    let mut previewing = false;
    let mut episode_preview = crate::jellyfin::Preview::default();
    let mut displayed_episode = None;
    let playback = crate::media::watch();
    let mut now_playing: Option<(crate::media::Track, infobar::NowPlaying)> = None;
    let mut last_time = String::new();
    println!("Connected to Neo. Listening for input events...");
    loop {
        let time = Local::now().format("%H:%M").to_string();
        let mut changed = false;
        let now = Instant::now();
        let mut restore_panel = false;
        let mut track_changed = false;
        state.available = updater.available.load(std::sync::atomic::Ordering::Relaxed);
        if updater.state.lock().unwrap().ready.is_some() {
            return Ok(());
        }
        let follow_focus = panels[state.page].follow_focus;
        if ((!follow_focus && state.overlay.is_none())
            || previous.is_some_and(|s| s.overlay != state.overlay))
            && apps.take().is_some()
        {
            // The plugin owned all eight keys and the LCD. Restore every surface.
            previous = None;
            displayed_video = None;
            displayed = None;
            displayed_episode = None;
            previewing = false;
            restore_panel = true;
            if let Some((_, view)) = &mut now_playing {
                view.invalidate();
            }
        }
        for update in playback.try_iter() {
            next_up.update(update.playback.as_ref(), now);
            player = update.player;
            music_status = update
                .playback
                .as_ref()
                .map(|p| p.status)
                .unwrap_or_default();
            match update.playback {
                Some(crate::media::Playback {
                    status,
                    track,
                    cover,
                    position,
                    ..
                }) => {
                    let new_track = now_playing.as_ref().is_none_or(|(old, _)| old != &track);
                    if new_track {
                        track_changed = true;
                        lyrics.sync(None);
                        let view = infobar::NowPlaying::new(&renderer.font, &track, now)?;
                        motion.request(track.source.clone());
                        now_playing = Some((track, view));
                    }
                    lyrics.sync_playback(position, status == Status::Paused, now);
                    if let Some((_, view)) = &mut now_playing {
                        view.set_paused(status == Status::Paused, now);
                    }
                    if let (Some((_, view)), Some(art)) = (&mut now_playing, cover) {
                        view.set_cover(&art);
                    }
                }
                None => {
                    track_changed = true;
                    restore_panel = true;
                    lyrics.sync(None);
                    motion.request(None);
                    now_playing = None;
                }
            }
        }
        let video = jellyfin.current(now).filter(|v| v.preferred(music_status));
        state.video = video.map(|v| v.controls);
        state.status = video.map_or(music_status, |v| v.status);
        let video_changed = displayed_video.as_ref() != video;
        if video.is_none() && displayed_video.take().is_some() {
            displayed = None;
            restore_panel = true;
            if let Some((_, view)) = &mut now_playing {
                view.invalidate();
            }
        }
        let status_changed = previous.is_none_or(|old| old.status != state.status);
        let artwork_changed = match video {
            Some(v) => displayed_video.as_ref().is_none_or(|old| !v.same_item(old)),
            None => track_changed || previous.is_some_and(|old| old.video.is_some()),
        };
        if artwork_changed || status_changed {
            artwork_key.prompt = None;
        }
        if track_changed
            || previous.is_none_or(|old| {
                old.lyrics != state.lyrics || old.video.is_some() != state.video.is_some()
            })
        {
            lyrics.select(
                video.is_none() && state.lyrics,
                now_playing.as_ref().map(|(track, _)| track),
            );
        }
        let active = now_playing
            .as_ref()
            .and_then(|(track, _)| track.source.as_ref());
        let portrait = motion.take_portrait();
        let album_id = motion.take_album_id(active);
        if let Some(frames) = motion.take(active)
            && let Some((_, view)) = &mut now_playing
        {
            view.animate(frames, now);
        }
        if let Some(id) = album_id
            && let Some((_, view)) = &mut now_playing
        {
            view.album_id = Some(id);
        }
        if let Some(image) = portrait
            && let Some((_, view)) = &mut now_playing
        {
            view.portrait = Some(image);
        }
        shortcuts.tick(&mut state, now);
        if follow_focus || state.overlay.is_some() {
            artwork_key = ArtworkKey::default();
            let host = apps.get_or_insert_with(|| {
                if state.overlay.is_some() {
                    crate::plugins::Host::manager(
                        if matches!(state.overlay, Some(crate::engine::Overlay::Updates)) {
                            Some(updater.clone())
                        } else {
                            None
                        },
                    )
                } else {
                    crate::plugins::Host::start()
                }
            });
            changed |= host.draw(&renderer.font, |key, data| {
                match key {
                    Some(key) => device.write_image(key, data)?,
                    None => device.write_lcd_fill(data)?,
                }
                Ok(())
            })?;
        } else {
            let artwork = match video {
                Some(v) => v.key_artwork(),
                None => now_playing
                    .as_ref()
                    .and_then(|(_, view)| view.artwork(now, state.lyrics)),
            };
            if video.is_none()
                && motion.portrait_pending()
                && !state.lyrics
                && let Some(key) = ArtworkKey::slot(&panels[state.page])
            {
                state.loading[key as usize] =
                    Some(spinner_index(now.duration_since(spinner_epoch)));
            }
            artwork_key.expire(now);
            changed |= artwork_key.write_keys(
                renderer,
                panels,
                previous,
                state,
                artwork,
                |key, data| {
                    device.write_image(key, data)?;
                    Ok(())
                },
            )?;
            let panel_changed =
                previous.is_none_or(|old| old.page != state.page) || last_time != time;
            let episode = episode_preview.current(video, now);
            let leaving_episode = displayed_episode.is_some() && episode.is_none();
            let show_next = next_up.tick(now) && video.is_none() && episode.is_none();
            if (previewing && !show_next) || leaving_episode {
                displayed = None;
                restore_panel = true;
                if let Some((_, view)) = &mut now_playing {
                    view.invalidate();
                }
            }
            if video_changed {
                displayed_video = video.cloned();
            }
            let frame = if let Some(ep) = &episode {
                if displayed_episode.as_ref() != Some(ep) {
                    Some(ep.frame(&renderer.font)?)
                } else {
                    None
                }
            } else if let Some(v) = video {
                if video_changed || leaving_episode {
                    Some(infobar::video(&renderer.font, v)?)
                } else {
                    None
                }
            } else if show_next {
                next_up.frame(&renderer.font, !previewing)?
            } else if state.lyrics && now_playing.is_some() {
                let page = lyrics.display(now);
                if !status_changed && displayed.as_ref() == Some(page) {
                    None
                } else {
                    displayed = Some(page.clone());
                    Some(infobar::lyrics(
                        &renderer.font,
                        page,
                        state.status == Status::Paused,
                    )?)
                }
            } else {
                if displayed.take().is_some()
                    && let Some((_, view)) = &mut now_playing
                {
                    view.invalidate();
                }
                match &mut now_playing {
                    Some((_, view)) => view.frame(now)?,
                    None if restore_panel || panel_changed => Some(infobar::render(
                        &renderer.font,
                        &panels[state.page].name,
                        state.page,
                        panels.len(),
                        &time,
                    )?),
                    None => None,
                }
            };
            displayed_episode = episode;
            previewing = show_next;
            if let Some(data) = frame {
                device.write_lcd_fill(&data)?;
                last_time = time;
                changed = true;
            }
        }
        if changed {
            device.flush()?;
        }
        if probe {
            return Ok(());
        }
        previous = Some(state);
        // Include JPEG encoding and HID writes in the frame budget.
        let wait = Duration::from_millis(100)
            .saturating_sub(now.elapsed())
            .max(Duration::from_millis(1));
        for event in reader.read(Some(wait))? {
            let before = state;
            // Do not pass keys from the closing batch through to the underlying layout.
            if previous.is_some_and(|s| s.overlay.is_some() && state.overlay.is_none())
                && let elgato_streamdeck::DeviceStateUpdate::ButtonDown(key) = event
            {
                if let Some(held) = state.held.get_mut(key as usize) {
                    *held = true;
                }
                continue;
            }
            let action = state.update(event, panels);
            if before.overlay != state.overlay {
                continue;
            }
            if panels[before.page].follow_focus || before.overlay.is_some() {
                if let elgato_streamdeck::DeviceStateUpdate::ButtonDown(key) = event
                    && before.held.get(key as usize) == Some(&false)
                    && previous
                        .is_some_and(|s| s.page == before.page && s.overlay == before.overlay)
                    && let Some(host) = &mut apps
                {
                    host.press(key as usize);
                }
                continue;
            }
            if let Some(v) = &displayed_video {
                let image = v.key_artwork().filter(|_| {
                    v.poster_id().is_some() && previous.is_some_and(|s| s.page == state.page)
                });
                if artwork_key.handle(before, state, panels, image, &renderer.font, Instant::now())
                    && let Some(id) = v.poster_id()
                {
                    crate::wikipedia::open(Target::Jellyfin(id.into()), v.article_search());
                }
            } else if let Some((track, view)) = &now_playing {
                let pressed_at = Instant::now();
                // Freeze the frame actually sent to the key before this input batch.
                let image = view.artwork(now, state.lyrics).filter(|_| {
                    previous.is_some_and(|s| s.page == state.page && s.lyrics == state.lyrics)
                        && (!state.lyrics || view.album_id.is_some() || !track.album.is_empty())
                });
                if artwork_key.handle(before, state, panels, image, &renderer.font, pressed_at)
                    && let Some((target, search)) = article_target(track, view, state.lyrics)
                {
                    crate::wikipedia::open(target, search);
                }
            }
            let result = match action {
                Some(Action::LaunchApplication { command, args }) => action::launch(command, args),
                Some(Action::Media { control }) if displayed_video.is_some() => jellyfin.send(
                    displayed_video.as_ref().unwrap(),
                    crate::jellyfin::CommandKey::Media(*control),
                    Instant::now(),
                ),
                Some(Action::ToggleLyrics {}) if displayed_video.is_some() => jellyfin.send(
                    displayed_video.as_ref().unwrap(),
                    crate::jellyfin::CommandKey::Subtitles,
                    Instant::now(),
                ),
                Some(Action::Media { control }) => media
                    .try_send(action::Request::Transport(*control, player.clone()))
                    .context("Sending media control"),
                Some(shortcut @ (Action::OpenSidra {} | Action::SidraPlaylist { .. })) => {
                    let elgato_streamdeck::DeviceStateUpdate::ButtonDown(key) = event else {
                        continue;
                    };
                    let url = match shortcut {
                        Action::SidraPlaylist { url } => Some(url.clone()),
                        _ => None,
                    };
                    shortcuts.start(&media, before.page, key as usize, url, Instant::now())
                }
                _ => continue,
            };
            if let Err(err) = result {
                eprintln!("Action failed: {err:#}");
            }
        }
    }
}

struct PendingShortcut {
    page: usize,
    key: usize,
    started: Instant,
    done: mpsc::Receiver<action::ShortcutResult>,
    playback_started: Option<Instant>,
}

#[derive(Default)]
struct Shortcuts(Vec<PendingShortcut>);

impl Shortcuts {
    fn start(
        &mut self,
        media: &mpsc::SyncSender<action::Request>,
        page: usize,
        key: usize,
        url: Option<String>,
        now: Instant,
    ) -> Result<()> {
        if self.0.iter().any(|p| p.page == page && p.key == key) {
            return Ok(());
        }
        let (done, rx) = mpsc::channel();
        media
            .try_send(action::Request::Sidra { url, done })
            .context("Sending Sidra shortcut")?;
        self.0.push(PendingShortcut {
            page,
            key,
            started: now,
            done: rx,
            playback_started: None,
        });
        Ok(())
    }

    fn tick(&mut self, state: &mut State, now: Instant) {
        state.loading.fill(None);
        self.0.retain_mut(|pending| {
            if pending.playback_started.is_none() {
                match pending.done.try_recv() {
                    Ok(action::ShortcutResult::PlaybackStarted) => {
                        pending.playback_started = Some(now)
                    }
                    Err(mpsc::TryRecvError::Empty) => (),
                    _ => return false,
                }
            }
            // The media polling loop may be one sample behind OpenUri. Avoid
            // flashing the idle playlist icon just before the transport appears.
            if let Some(started) = pending.playback_started
                && (state.status != Status::Idle
                    || now.duration_since(started) >= Duration::from_secs(1))
            {
                return false;
            }
            if state.page == pending.page && state.status == Status::Idle {
                state.loading[pending.key] =
                    Some(spinner_index(now.duration_since(pending.started)));
            }
            true
        });
    }
}

fn spinner_index(elapsed: Duration) -> usize {
    (elapsed.as_millis() / 100) as usize % crate::renderer::SPINNER_FRAMES
}

fn article_target(
    track: &crate::media::Track,
    view: &infobar::NowPlaying,
    lyrics: bool,
) -> Option<(Target, String)> {
    if lyrics {
        let search = format!("{} {} album", track.album, track.artists);
        Some((Target::Album(view.album_id), search))
    } else {
        let artist = view.portrait.as_ref()?;
        Some((
            Target::Artist(artist.id),
            artist.name.as_ref().unwrap_or(&track.artists).clone(),
        ))
    }
}

#[derive(Default)]
struct ArtworkKey {
    last: Option<(u8, RgbImage)>,
    prompt: Option<(Instant, RgbImage)>,
}

impl ArtworkKey {
    fn expire(&mut self, now: Instant) {
        if self.prompt.as_ref().is_some_and(|(until, _)| now >= *until) {
            self.prompt = None;
        }
    }

    fn handle(
        &mut self,
        before: State,
        state: State,
        panels: &[Panel],
        image: Option<&RgbImage>,
        font: &ab_glyph::FontRef,
        now: Instant,
    ) -> bool {
        if before.page != state.page || before.lyrics != state.lyrics {
            self.prompt = None;
            return false;
        }
        let (Some(key), Some(image)) = (Self::slot(&panels[state.page]), image) else {
            return false;
        };
        if before.held[key as usize] || !state.held[key as usize] {
            return false;
        }
        self.expire(now);
        if self.prompt.take().is_some() {
            return true;
        }
        self.prompt = Some((
            now + Duration::from_secs(3),
            crate::renderer::read_more(font, image),
        ));
        false
    }

    fn slot(panel: &Panel) -> Option<u8> {
        let below = panel
            .buttons
            .iter()
            .find(|b| matches!(b.action, Action::ToggleLyrics {}))?
            .position
            + 4;
        (below < KEYS && !panel.buttons.iter().any(|b| b.position == below)).then_some(below as u8)
    }

    fn write_keys(
        &mut self,
        renderer: &Renderer,
        panels: &[Panel],
        previous: Option<State>,
        state: State,
        artwork: Option<&RgbImage>,
        mut write: impl FnMut(u8, &[u8]) -> Result<()>,
    ) -> Result<bool> {
        let artwork = self.prompt.as_ref().map(|(_, image)| image).or(artwork);
        let current =
            artwork.and_then(|image| Self::slot(&panels[state.page]).map(|key| (key, image)));
        let new_key = current.map(|(key, _)| key);
        let old_key = self.last.as_ref().map(|(key, _)| *key);
        let mut changed = false;
        // Restore the underlying key even when both panels have the same blank slot.
        for (key, data) in updates(renderer, previous, state) {
            if Some(key) != old_key && Some(key) != new_key {
                write(key, data)?;
                changed = true;
            }
        }
        if let Some(key) = old_key
            && Some(key) != new_key
        {
            write(key, renderer.state_key(state, key as usize))?;
            self.last = None;
            changed = true;
        }
        if let Some((key, image)) = current
            && self
                .last
                .as_ref()
                .is_none_or(|(old, frame)| *old != key || frame != image)
        {
            let data = convert_image(Kind::Neo, DynamicImage::ImageRgb8(image.clone()))?;
            write(key, &data)?;
            self.last = Some((key, image.clone()));
            changed = true;
        }
        Ok(changed)
    }
}

fn updates(
    renderer: &Renderer,
    previous: Option<State>,
    state: State,
) -> impl Iterator<Item = (u8, &[u8])> {
    (0..KEYS).filter_map(move |key| {
        let image = renderer.state_key(state, key);
        if let Some(old) = previous
            && ((old.page == state.page
                && old.available == state.available
                && old.status == state.status
                && old.video == state.video
                && old.lyrics == state.lyrics
                && old.loading[key] == state.loading[key]
                && old.held[key] == state.held[key])
                || renderer.state_key(old, key) == image)
        {
            return None;
        }
        Some((key as u8, image))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_more_requires_two_separate_presses_and_respects_cancellation() {
        use elgato_streamdeck::DeviceStateUpdate::*;
        let panels = crate::config::load(None).unwrap();
        let renderer = Renderer::new(&panels).unwrap();
        let mut state = State {
            page: panels.iter().position(|p| p.name == "Media").unwrap(),
            ..State::default()
        };
        let mut key = ArtworkKey::default();
        let artist = crate::motion::Portrait {
            id: 1,
            name: None,
            image: RgbImage::from_pixel(96, 96, image::Rgb([120; 3])),
        };
        let start = Instant::now();
        let mut input = |key: &mut ArtworkKey, event, ms| {
            let before = state;
            state.update(event, &panels);
            key.handle(
                before,
                state,
                &panels,
                (!state.lyrics).then_some(&artist.image),
                &renderer.font,
                start + Duration::from_millis(ms),
            )
        };
        assert!(!input(&mut key, ButtonDown(7), 0));
        let overlay = &key.prompt.as_ref().unwrap().1;
        assert_eq!(overlay.get_pixel(0, 0).0, [40; 3]);
        assert!(overlay.pixels().any(|pixel| pixel[0] > 220));
        assert!(!input(&mut key, ButtonDown(7), 100));
        assert!(!input(&mut key, ButtonUp(7), 200));
        assert!(input(&mut key, ButtonDown(7), 2999));
        assert!(key.prompt.is_none());
        input(&mut key, ButtonUp(7), 3000);
        assert!(!input(&mut key, ButtonDown(7), 3100));
        input(&mut key, ButtonUp(7), 3200);
        assert!(!input(&mut key, ButtonDown(7), 6100));
        input(&mut key, ButtonUp(7), 6200);
        key.expire(start + Duration::from_millis(9100));
        assert!(key.prompt.is_none());
        input(&mut key, ButtonDown(7), 9200);
        input(&mut key, ButtonUp(7), 9300);
        input(&mut key, TouchPointDown(1), 9400);
        assert!(key.prompt.is_none());
        input(&mut key, TouchPointDown(0), 9500);
        input(&mut key, ButtonDown(7), 9600);
        input(&mut key, ButtonUp(7), 9700);
        input(&mut key, ButtonDown(3), 9800);
        assert!(key.prompt.is_none());
        assert!(!input(&mut key, ButtonDown(7), 9900));
        assert!(key.prompt.is_none());
    }

    #[test]
    fn album_prompt_freezes_the_cover_and_resumes_after_timeout() -> Result<()> {
        let panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let state = State {
            page: panels.iter().position(|p| p.name == "Media").unwrap(),
            lyrics: true,
            ..State::default()
        };
        let mut down = state;
        down.held[7] = true;
        let mut key = ArtworkKey::default();
        let now = Instant::now();
        let track = crate::media::Track {
            album: "Test Album".into(),
            artists: "Example".into(),
            ..Default::default()
        };
        let mut view = infobar::NowPlaying::new(&renderer.font, &track, now)?;
        let first = RgbImage::from_pixel(96, 96, image::Rgb([120, 0, 0]));
        let later = RgbImage::from_pixel(96, 96, image::Rgb([0, 120, 0]));
        assert!(article_target(&track, &view, false).is_none());
        assert_eq!(
            article_target(&track, &view, true),
            Some((Target::Album(None), "Test Album Example album".into()))
        );
        view.album_id = Some(42);
        view.portrait = Some(crate::motion::Portrait {
            id: 7,
            name: None,
            image: first.clone(),
        });
        assert_eq!(
            article_target(&track, &view, false).unwrap().0,
            Target::Artist(7)
        );
        assert_eq!(
            article_target(&track, &view, true).unwrap().0,
            Target::Album(Some(42))
        );

        let press = |key: &mut ArtworkKey, ms| {
            key.handle(
                state,
                down,
                &panels,
                Some(&first),
                &renderer.font,
                now + Duration::from_millis(ms),
            )
        };
        let draw = |key: &mut ArtworkKey, art: &RgbImage| {
            let mut writes = Vec::new();
            key.write_keys(
                &renderer,
                &panels,
                Some(state),
                state,
                Some(art),
                |k, data| {
                    writes.push((k, data.to_vec()));
                    Ok(())
                },
            )
            .unwrap();
            writes
        };
        assert!(!press(&mut key, 0));
        assert_eq!(draw(&mut key, &first)[0].0, 7);
        assert!(draw(&mut key, &later).is_empty());
        key.expire(now + Duration::from_secs(3));
        assert_eq!(draw(&mut key, &later).len(), 1);
        assert!(!press(&mut key, 3100));
        assert!(press(&mut key, 4100));
        assert!(key.prompt.is_none());
        Ok(())
    }

    #[test]
    fn artwork_follows_playback_and_restores_the_underlying_key() -> Result<()> {
        let mut panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let page = panels.iter().position(|p| p.name == "Media").unwrap();
        let on = State {
            page,
            lyrics: true,
            ..State::default()
        };
        let off = State {
            lyrics: false,
            ..on
        };
        let home = State { page: 0, ..on };
        let mut key = ArtworkKey::default();
        let mut draw = |old, state, art: Option<&RgbImage>| {
            let mut writes = Vec::new();
            key.write_keys(&renderer, &panels, Some(old), state, art, |k, bytes| {
                writes.push((k, bytes.to_vec()));
                Ok(())
            })
            .unwrap();
            writes
        };
        let start = Instant::now();
        let mut view = infobar::NowPlaying::new(&renderer.font, &Default::default(), start)?;
        let red = RgbImage::from_pixel(96, 96, image::Rgb([255, 0, 0]));
        let blue = RgbImage::from_pixel(96, 96, image::Rgb([0, 0, 255]));
        view.set_cover(&red);
        assert!(draw(off, off, view.artwork(start, false)).is_empty());
        let initial = draw(off, on, view.artwork(start, true));
        assert_eq!(
            initial.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
            [3, 7]
        );
        let decoded = image::load_from_memory(&initial[1].1)?;
        assert_eq!((decoded.width(), decoded.height()), (96, 96));
        view.animate(vec![red, blue].into(), start);
        assert!(draw(on, on, view.artwork(start, true)).is_empty());
        let second = view.artwork(start + Duration::from_millis(100), true);
        let next = draw(on, on, second);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].0, 7);
        assert_ne!(initial[1].1, next[0].1);
        let blank = renderer.state_key(on, 7).to_vec();
        assert_eq!(draw(on, on, None), [(7, blank.clone())]);
        draw(on, on, second);
        assert!(draw(on, off, view.artwork(start, false)).contains(&(7, blank)));
        view.portrait = Some(crate::motion::Portrait {
            id: 1,
            name: None,
            image: RgbImage::from_pixel(96, 96, image::Rgb([0, 255, 0])),
        });
        let artist = draw(off, off, view.artwork(start, false));
        assert_eq!(artist.len(), 1);
        assert_eq!(artist[0].0, 7);
        assert!(
            draw(
                off,
                off,
                view.artwork(start + Duration::from_secs(1), false)
            )
            .is_empty()
        );
        let second = view.artwork(start + Duration::from_millis(100), true);
        draw(off, on, second);
        assert!(draw(on, home, second).contains(&(7, renderer.state_key(home, 7).to_vec())));
        let custom = panels[0].buttons.pop().unwrap();
        panels[page].buttons.push(custom);
        assert_eq!(ArtworkKey::slot(&panels[page]), None);
        Ok(())
    }

    #[test]
    fn portrait_spinner_animates_and_clears_only_the_artwork_key() -> Result<()> {
        let panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let page = panels.iter().position(|p| p.name == "Media").unwrap();
        let key = ArtworkKey::slot(&panels[page]).unwrap();
        for status in [Status::Playing, Status::Paused] {
            let blank = State {
                page,
                status,
                ..State::default()
            };
            let mut first = blank;
            first.loading[key as usize] = Some(spinner_index(Duration::ZERO));
            let mut next = first;
            next.loading[key as usize] = Some(spinner_index(Duration::from_millis(100)));
            for (old, new) in [(blank, first), (first, next), (next, blank)] {
                let writes = updates(&renderer, Some(old), new).collect::<Vec<_>>();
                assert_eq!(writes, [(key, renderer.state_key(new, key as usize))]);
            }
        }
        Ok(())
    }

    #[test]
    fn shortcut_loading_tracks_each_request_and_only_redraws_its_key() -> Result<()> {
        let panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let page = panels.iter().position(|p| p.name == "Media").unwrap();
        let idle = State {
            page,
            ..State::default()
        };
        let mut state = idle;
        let mut loading = Shortcuts::default();
        let (tx, rx) = mpsc::sync_channel(2);
        let start = Instant::now();
        for key in [0, 1] {
            let url = (key == 1).then(|| "playlist".to_owned());
            loading.start(&tx, page, key, url.clone(), start)?;
            loading.start(&tx, page, key, url, start)?;
            let action::Request::Sidra { done, .. } = rx.try_recv()? else {
                panic!("expected Sidra")
            };
            assert!(rx.try_recv().is_err());
            loading.tick(&mut state, start);
            assert_eq!(
                updates(&renderer, Some(idle), state)
                    .map(|(key, _)| key)
                    .collect::<Vec<_>>(),
                [key as u8]
            );
            let first = state;
            loading.tick(&mut state, start + Duration::from_millis(100));
            assert_ne!(
                renderer.state_key(first, key),
                renderer.state_key(state, key)
            );
            state.page = 0;
            loading.tick(&mut state, start + Duration::from_millis(200));
            assert_eq!(state.loading, [None; KEYS]);
            state.page = page;
            loading.tick(&mut state, start + Duration::from_millis(300));
            assert!(state.loading[key].is_some());
            if key == 0 {
                done.send(action::ShortcutResult::Finished).unwrap();
            } else {
                done.send(action::ShortcutResult::PlaybackStarted).unwrap();
                loading.tick(&mut state, start + Duration::from_millis(350));
                assert!(state.loading[key].is_some());
                state.status = Status::Playing;
            }
            loading.tick(&mut state, start + Duration::from_millis(400));
            assert_eq!(state.loading, [None; KEYS]);
            assert!(loading.0.is_empty());
        }
        Ok(())
    }

    #[test]
    fn dropped_request_clears_the_spinner() -> Result<()> {
        let mut state = State::default();
        let mut loading = Shortcuts::default();
        let (tx, rx) = mpsc::sync_channel(1);
        let now = Instant::now();
        loading.start(&tx, 0, 0, None, now)?;
        loading.tick(&mut state, now);
        assert_eq!(state.loading[0], Some(0));
        drop(rx);
        loading.tick(&mut state, now);
        assert_eq!(state.loading[0], None);
        Ok(())
    }

    #[test]
    fn idle_shortcuts_switch_images_and_actions_together() -> Result<()> {
        use elgato_streamdeck::DeviceStateUpdate::*;
        let panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let mut idle = State {
            page: panels.iter().position(|p| p.name == "Media").unwrap(),
            ..State::default()
        };
        let mut active = State {
            status: Status::Playing,
            ..idle
        };
        let changed: Vec<_> = updates(&renderer, Some(idle), active)
            .map(|(key, _)| key)
            .collect();
        assert_eq!(changed, [0, 1, 2]);
        let mut paused = State {
            status: Status::Paused,
            ..active
        };
        assert_eq!(
            updates(&renderer, Some(active), paused)
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            [1]
        );
        assert!(matches!(
            paused.update(ButtonDown(1), &panels),
            Some(Action::Media {
                control: action::Control::PlayPause
            })
        ));
        assert_ne!(renderer.state_key(idle, 0), renderer.state_key(idle, 1));
        assert_eq!(renderer.state_key(idle, 2), renderer.state_key(idle, 7));
        assert!(matches!(
            idle.update(ButtonDown(0), &panels),
            Some(Action::OpenSidra {})
        ));
        assert!(
            matches!(idle.update(ButtonDown(1),&panels),Some(Action::SidraPlaylist{url}) if url=="https://music.apple.com/lv/playlist/katru-dienu/pl.u-11zBJyatN02BPG8")
        );
        assert!(idle.update(ButtonDown(2), &panels).is_none());
        assert_eq!(renderer.state_key(idle, 2), renderer.state_key(idle, 7));
        for key in 0..3 {
            assert!(matches!(
                active.update(ButtonDown(key), &panels),
                Some(Action::Media { .. })
            ));
        }
        idle.status = Status::Playing;
        assert!(idle.update(ButtonDown(1), &panels).is_none());
        assert!(idle.update(ButtonUp(1), &panels).is_none());
        Ok(())
    }

    #[test]
    fn lyrics_toggle_lights_only_the_media_key() {
        let panels = crate::config::load(None).unwrap();
        let renderer = Renderer::new(&panels).unwrap();
        for (page, panel) in panels.iter().enumerate() {
            let off = State {
                page,
                ..State::default()
            };
            let on = State {
                lyrics: true,
                ..off
            };
            let changed: Vec<_> = updates(&renderer, Some(off), on)
                .map(|(key, _)| key)
                .collect();
            if panel.name == "Media" {
                assert_eq!(changed, [3]);
            } else {
                assert!(changed.is_empty());
            }
        }
    }

    #[test]
    fn writes_only_changed_keys_and_clears_unused_slots() {
        let mut panels = crate::config::load(None).unwrap();
        panels[1].buttons.clear();
        let renderer = Renderer::new(&panels).unwrap();
        let home = State::default();
        assert_eq!(updates(&renderer, None, home).count(), 8);
        assert_eq!(updates(&renderer, Some(home), home).count(), 0);
        let mut pressed = home;
        pressed.held[2] = true;
        assert_eq!(updates(&renderer, Some(home), pressed).next().unwrap().0, 2);
        assert_eq!(updates(&renderer, Some(pressed), home).count(), 1);
        let empty = State { page: 1, ..home };
        let cleared: Vec<_> = updates(&renderer, Some(home), empty)
            .map(|(key, _)| key)
            .collect();
        assert_eq!(cleared, [0, 1, 2, 3, 5, 6, 7]);
        let mut marked = State {
            available: true,
            ..home
        };
        assert_eq!(
            updates(&renderer, Some(home), marked)
                .map(|p| p.0)
                .collect::<Vec<_>>(),
            [5]
        );
        marked.update(elgato_streamdeck::DeviceStateUpdate::ButtonDown(5), &panels);
        assert_eq!(panels[marked.page].name, "System");
        marked.update(elgato_streamdeck::DeviceStateUpdate::ButtonDown(4), &panels);
        assert!(matches!(
            marked.overlay,
            Some(crate::engine::Overlay::Updates)
        ));
        marked.update(
            elgato_streamdeck::DeviceStateUpdate::TouchPointDown(0),
            &panels,
        );
        assert!(marked.overlay.is_none());
        assert_eq!(renderer.key(1, 0, false), renderer.key(1, 7, true));
        let lcd = infobar::render(&renderer.font, "Home", 0, 3, "12:00").unwrap();
        assert_eq!(image::load_from_memory(&lcd).unwrap().width(), 248);
    }
}
