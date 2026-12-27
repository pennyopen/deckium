// SPDX-License-Identifier: MPL-2.0
use anyhow::{Result, ensure};
use dbus::{
    arg::{PropMap, prop_cast},
    blocking::{Connection, stdintf::org_freedesktop_dbus::Properties},
};
use image::{ImageReader, Limits, RgbImage, imageops::FilterType};
use percent_encoding::percent_decode_str;
use std::{
    fs::File,
    io::{Cursor, Read},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artists: String,
    pub album: String,
    pub duration: u64,
    pub art_url: String,
    pub source: Option<crate::motion::Source>,
}

fn track(metadata: &PropMap) -> Track {
    let string = |key| {
        prop_cast::<String>(metadata, key)
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let artists = prop_cast::<Vec<String>>(metadata, "xesam:artist")
        .map(|names| {
            names
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_else(|| string("xesam:artist"));
    Track {
        title: string("xesam:title"),
        artists,
        album: string("xesam:album"),
        duration: prop_cast::<i64>(metadata, "mpris:length")
            .copied()
            .unwrap_or(0)
            .max(0) as u64
            / 1_000_000,
        art_url: string("mpris:artUrl"),
        source: crate::motion::Source::parse(&string("xesam:url")),
    }
}

#[derive(Clone, Copy)]
pub struct Position {
    pub ms: u64,
    pub sampled: Instant,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
}

pub struct Playback {
    pub status: Status,
    pub track: Track,
    pub position: Option<Position>,
    pub cover: Option<RgbImage>,
    pub next: Option<Track>,
}

#[derive(Default)]
pub struct Session {
    pub player: Option<String>,
    pub playback: Option<Playback>,
}

fn queued_track(conn: &Connection, current: &dbus::Path<'_>) -> Result<Option<Track>> {
    const LIST: &str = "org.mpris.MediaPlayer2.TrackList";
    let proxy = conn.with_proxy(
        crate::action::SIDRA,
        "/org/mpris/MediaPlayer2",
        Duration::from_millis(250),
    );
    let repeat: String = proxy.get("org.mpris.MediaPlayer2.Player", "LoopStatus")?;
    if repeat == "Track" {
        return Ok(None);
    }
    // Sidra publishes a sliding window in playback order, including shuffle.
    let ids: Vec<dbus::Path<'static>> = proxy.get(LIST, "Tracks")?;
    let Some(pair) = ids.windows(2).find(|pair| pair[0] == *current) else {
        return Ok(None);
    };
    let (items,): (Vec<PropMap>,) =
        proxy.method_call(LIST, "GetTracksMetadata", (vec![pair[1].clone()],))?;
    Ok(items.first().map(track).filter(|t| !t.title.is_empty()))
}

fn session(conn: &Connection, previous: Option<(&str, &Track)>) -> Result<Session> {
    const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
    let timeout = Duration::from_millis(500);
    let daemon = conn.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", timeout);
    let (mut names,): (Vec<String>,) =
        daemon.method_call("org.freedesktop.DBus", "ListNames", ())?;
    names.retain(|name| name.starts_with("org.mpris.MediaPlayer2."));
    // Prefer the current player among ties, but a playing source always wins.
    names.sort_by_key(|name| (previous.is_none_or(|(old, _)| old != name), name.clone()));
    let mut selected = None;
    for name in names {
        let proxy = conn.with_proxy(name.as_str(), "/org/mpris/MediaPlayer2", timeout);
        let status = match proxy.get::<String>(PLAYER, "PlaybackStatus").as_deref() {
            Ok("Playing") => Status::Playing,
            Ok("Paused") if selected.is_none() => Status::Paused,
            _ => continue,
        };
        let metadata = proxy.get::<PropMap>(PLAYER, "Metadata").unwrap_or_default();
        let mut item = track(&metadata);
        if item.title.is_empty() && status == Status::Paused {
            // Some players clear metadata on pause. Don't revive an idle player
            // unless we were already tracking a loaded item from that source.
            let Some((_, last)) = previous.filter(|(old, t)| *old == name && !t.title.is_empty())
            else {
                continue;
            };
            item = last.clone();
        }
        let id = prop_cast::<dbus::Path<'static>>(&metadata, "mpris:trackid").cloned();
        selected = Some((name, item, status, id));
        if status == Status::Playing {
            break;
        }
    }
    let Some((name, track, status, id)) = selected else {
        return Ok(Session::default());
    };
    let position = conn
        .with_proxy(name.as_str(), "/org/mpris/MediaPlayer2", timeout)
        .get::<i64>(PLAYER, "Position")
        .ok()
        .filter(|p| *p >= 0)
        .map(|p| Position {
            ms: p as u64 / 1000,
            sampled: Instant::now(),
        });
    let next = if name == crate::action::SIDRA
        && status == Status::Playing
        && track.duration > 0
        && position.is_some_and(|p| track.duration * 1000 <= p.ms + 20000)
        && let Some(id) = id
    {
        queued_track(conn, &id).ok().flatten()
    } else {
        None
    };
    Ok(Session {
        player: Some(name),
        playback: Some(Playback {
            status,
            track,
            position,
            cover: None,
            next,
        }),
    })
}

// Keep playback polling independent of slow artwork downloads and USB input.
pub fn watch() -> Receiver<Session> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (requests, jobs) = mpsc::channel::<String>();
        let (results, covers) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(url) = jobs.recv() {
                let url = jobs.try_iter().last().unwrap_or(url);
                let image = cover(&url).ok();
                if results.send((url, image)).is_err() {
                    break;
                }
            }
        });
        let mut connection = None;
        let mut last = None;
        let mut player: Option<String> = None;
        let mut cached: (String, Option<RgbImage>) = (String::new(), None);
        loop {
            if connection.is_none() {
                connection = Connection::new_session().ok();
            }
            let mut session = match connection
                .as_ref()
                .map(|conn| session(conn, player.as_deref().zip(last.as_ref())))
            {
                Some(Ok(track)) => track,
                _ => {
                    connection = None;
                    Session::default()
                }
            };
            let player_changed = player != session.player;
            player = session.player.clone();
            let current = &mut session.playback;
            let changed = last.as_ref() != current.as_ref().map(|p| &p.track);
            if let Some(p) = current {
                if changed && !p.track.art_url.is_empty() && p.track.art_url != cached.0 {
                    let _ = requests.send(p.track.art_url.clone());
                }
                if changed && p.track.art_url == cached.0 {
                    p.cover = cached.1.clone();
                }
            }
            let status = current.as_ref().map(|p| p.status).unwrap_or_default();
            let position = current.as_ref().and_then(|p| p.position);
            let next = current.as_ref().and_then(|p| p.next.clone());
            last = current.as_ref().map(|p| p.track.clone());
            if (changed || player_changed || current.is_some()) && tx.send(session).is_err() {
                break;
            }
            if let Ok((url, Some(image))) = covers.recv_timeout(Duration::from_millis(500))
                && let Some(t) = &last
                && t.art_url == url
            {
                cached = (url, Some(image.clone()));
                if tx
                    .send(Session {
                        player: player.clone(),
                        playback: Some(Playback {
                            status,
                            track: t.clone(),
                            position,
                            cover: Some(image),
                            next,
                        }),
                    })
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    rx
}

pub(crate) fn artwork_image(url: &str) -> Result<image::DynamicImage> {
    const MAX: u64 = 8 * 1024 * 1024;
    let bytes = if let Some(path) = url.strip_prefix("file://") {
        ensure!(path.starts_with('/'), "Expected local file");
        let path = percent_decode_str(path).decode_utf8()?;
        ensure!(
            std::fs::metadata(&*path)?.is_file(),
            "Expected regular file"
        );
        let mut bytes = Vec::new();
        File::open(&*path)?.take(MAX + 1).read_to_end(&mut bytes)?;
        bytes
    } else {
        ensure!(
            url.starts_with("https://") || url.starts_with("http://"),
            "Unsupported artwork URL"
        );
        let output = Command::new("curl")
            .args([
                "-q",
                "-fsSL",
                "--globoff",
                "--proto",
                "=http,https",
                "--max-time",
                "4",
                "--max-filesize",
                &MAX.to_string(),
                "--",
                url,
            ])
            .output()?;
        ensure!(output.status.success(), "Artwork download failed");
        output.stdout
    };
    ensure!(bytes.len() as u64 <= MAX, "Artwork too large");
    decode_image(bytes)
}

pub(crate) fn decode_image(bytes: Vec<u8>) -> Result<image::DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}

pub(crate) fn cover(url: &str) -> Result<RgbImage> {
    Ok(artwork_image(url)?
        .thumbnail(116, 116)
        .resize_to_fill(
            crate::motion::SIDE,
            crate::motion::SIDE,
            FilterType::Triangle,
        )
        .into_rgb8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::Variant;

    #[test]
    fn joins_artists_and_tolerates_missing_art() {
        let mut data = PropMap::new();
        data.insert("xesam:title".into(), Variant(Box::new("Song".to_string())));
        data.insert(
            "xesam:artist".into(),
            Variant(Box::new(vec!["A".to_string(), "B".to_string()])),
        );
        let t = track(&data);
        assert_eq!(t.title, "Song");
        assert_eq!(t.artists, "A, B");
        assert!(t.art_url.is_empty());
        assert!(cover("file://remote/path").is_err());
    }

    #[test]
    #[ignore = "requires Sidra with a queued track"]
    fn live_queue() -> Result<()> {
        let conn = Connection::new_session()?;
        let proxy = conn.with_proxy(
            crate::action::SIDRA,
            "/org/mpris/MediaPlayer2",
            Duration::from_secs(1),
        );
        let metadata: PropMap = proxy.get("org.mpris.MediaPlayer2.Player", "Metadata")?;
        let id = prop_cast::<dbus::Path<'static>>(&metadata, "mpris:trackid").unwrap();
        let next = queued_track(&conn, id)?.expect("No queued track");
        assert!(!next.title.is_empty());
        assert!(crate::motion::preview_cover(&next).is_some());
        Ok(())
    }

    #[test]
    #[ignore = "requires a playing MPRIS source with artwork"]
    fn live_infobar() -> Result<()> {
        let playback = session(&Connection::new_session()?, None)?
            .playback
            .expect("No playing source");
        assert!(playback.position.is_some());
        let t = playback.track;
        assert!(t.duration > 0);
        assert!(!t.title.is_empty() && !t.artists.is_empty());
        let image = cover(&t.art_url)?;
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let now = std::time::Instant::now();
        let mut view = crate::infobar::NowPlaying::new(&font, &t, now)?;
        view.set_cover(&image);
        let data = view.frame(now)?.unwrap();
        let lcd = image::load_from_memory(&data)?;
        assert_eq!((lcd.width(), lcd.height()), (248, 58));
        Ok(())
    }
}
