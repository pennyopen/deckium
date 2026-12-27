// SPDX-License-Identifier: MPL-2.0
use crate::media::{Playback, Status, Track};
use image::RgbImage;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(crate) const PREVIEW_MS: u64 = 6_000;
pub(crate) const MIN_VISIBLE: Duration = Duration::from_secs(2);
pub(crate) const GAP: Duration = Duration::from_millis(1500);

pub struct NextUp {
    requests: mpsc::Sender<Track>,
    results: mpsc::Receiver<(Track, RgbImage)>,
    queued: Option<Track>,
    cover: Option<RgbImage>,
    visible: Option<(Instant, Instant)>,
    dirty: bool,
}

impl NextUp {
    pub fn start() -> Self {
        let (requests, jobs) = mpsc::channel();
        let (images, results) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(job) = jobs.recv() {
                let track = jobs.try_iter().last().unwrap_or(job);
                if let Some(image) = crate::motion::preview_cover(&track)
                    && images.send((track, image)).is_err()
                {
                    break;
                }
            }
        });
        Self {
            requests,
            results,
            queued: None,
            cover: None,
            visible: None,
            dirty: false,
        }
    }

    pub fn update(&mut self, playback: Option<&Playback>, now: Instant) {
        // Keep the last frame through brief gaps in player metadata.
        let Some(p) = playback else { return };
        if p.status == Status::Paused {
            self.visible = None;
            return;
        }
        if p.track.title.is_empty() {
            return;
        }
        if let Some((start, until)) = &mut self.visible
            && self
                .queued
                .as_ref()
                .is_some_and(|t| t.title == p.track.title && t.artists == p.track.artists)
        {
            // The expected song arrived. Don't flash a late preview for one frame.
            *until = *start + MIN_VISIBLE;
            return;
        }
        let remaining = p
            .position
            .map(|pos| (p.track.duration * 1000).saturating_sub(pos.ms));
        if p.track.duration == 0 || remaining.is_none_or(|ms| ms > PREVIEW_MS) {
            self.visible = None;
        }
        let Some(next) = &p.next else { return };
        if self.queued.as_ref() != Some(next) {
            self.queued = Some(next.clone());
            self.cover = None;
            self.dirty = true;
            self.visible = None;
            let _ = self.requests.send(next.clone());
        }
        if remaining.is_some_and(|ms| ms <= PREVIEW_MS) && p.track.duration > 0 {
            let start = self.visible.map_or(now, |(start, _)| start);
            self.visible = Some((start, (now + GAP).max(start + MIN_VISIBLE)));
        }
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        for (track, image) in self.results.try_iter() {
            if Some(&track) == self.queued.as_ref() {
                self.cover = Some(image);
                self.dirty = true;
            }
        }
        if self.visible.is_some_and(|(_, until)| now >= until) {
            self.visible = None;
        }
        self.visible.is_some()
    }

    pub fn frame(
        &mut self,
        font: &ab_glyph::FontRef,
        entering: bool,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        if !entering && !self.dirty {
            return Ok(None);
        }
        self.dirty = false;
        let queued = self.queued.as_ref().unwrap();
        crate::infobar::next_up(
            font,
            &queued.title,
            &queued.artists,
            self.cover.as_ref(),
            "♫",
        )
        .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Position;

    fn sample(now: Instant, ms: u64) -> Playback {
        Playback {
            status: Status::Playing,
            track: Track {
                title: "Current".into(),
                duration: 100,
                ..Default::default()
            },
            position: Some(Position { ms, sampled: now }),
            cover: None,
            next: Some(Track {
                title: "Upcoming".into(),
                artists: "Artist".into(),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn six_second_preview_bridges_gap_and_exits_on_normal_transition() {
        let start = Instant::now();
        let mut preview = NextUp::start();
        preview.update(Some(&sample(start, 93999)), start);
        assert!(!preview.tick(start));
        preview.update(Some(&sample(start, 94000)), start);
        assert!(preview.tick(start));
        let end = start + Duration::from_secs(5);
        let mut p = sample(end, 99000);
        preview.update(Some(&p), end);
        preview.update(None, end);
        assert!(preview.tick(end + Duration::from_secs(1)));
        p.track = p.next.take().unwrap();
        preview.update(Some(&p), end + Duration::from_secs(1));
        assert!(!preview.tick(end + Duration::from_secs(1)));
    }

    #[test]
    fn late_preview_has_minimum_dwell_but_pause_and_seek_cancel_it() {
        let now = Instant::now();
        let mut preview = NextUp::start();
        let mut p = sample(now, 99500);
        preview.update(Some(&p), now);
        let mut incoming = sample(now, 0);
        incoming.track = p.next.clone().unwrap();
        preview.update(Some(&incoming), now + Duration::from_millis(500));
        assert!(preview.tick(now + Duration::from_millis(1999)));
        assert!(!preview.tick(now + MIN_VISIBLE));
        let later = now + MIN_VISIBLE;
        preview.update(Some(&p), later);
        p.status = Status::Paused;
        preview.update(Some(&p), later);
        assert!(!preview.tick(later));
        preview.update(Some(&sample(later, 95000)), later);
        preview.update(Some(&sample(later, 30000)), later);
        assert!(!preview.tick(later));
    }

    #[test]
    fn queue_changes_redraw_and_idle_expires() -> anyhow::Result<()> {
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let now = Instant::now();
        let mut preview = NextUp::start();
        let mut p = sample(now, 96000);
        preview.update(Some(&p), now);
        let frame = preview.frame(&font, true)?.unwrap();
        let image = image::load_from_memory(&frame)?;
        assert_eq!((image.width(), image.height()), (248, 58));
        assert!(preview.frame(&font, false)?.is_none());
        p.next.as_mut().unwrap().title = "Replacement".into();
        preview.update(Some(&p), now);
        assert_ne!(preview.frame(&font, false)?.unwrap(), frame);
        preview.update(None, now);
        assert!(!preview.tick(now + Duration::from_secs(3)));
        Ok(())
    }
}
