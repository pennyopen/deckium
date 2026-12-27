// SPDX-License-Identifier: MPL-2.0
//! Optional Apple Music artist portraits and motion artwork. Only resolve public catalog IDs and
//! silent, single-file artwork renditions. Other formats retain the MPRIS cover.
use anyhow::{Context, Result, ensure};
use image::{GenericImageView, RgbImage, RgbaImage, imageops};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
};

const APPLE: &str = "https://music.apple.com/";
const VIDEO: &str = "https://mvod.itunes.apple.com/itunes-assets/";
pub const FPS: u32 = 10;
// Decode once at Neo key resolution. The InfoBar uses a smaller thumbnail.
pub const SIDE: u32 = 96;
pub type Frames = Arc<[RgbImage]>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Song(String),
    Album(String),
}

impl Source {
    pub fn parse(url: &str) -> Option<Self> {
        let path = url
            .strip_prefix(APPLE)?
            .split(['?', '#'])
            .next()?
            .trim_end_matches('/');
        let mut parts = path.split('/');
        let mut kind = parts.next()?;
        let mut region = String::new();
        if kind.len() == 2 && kind.bytes().all(|c| c.is_ascii_alphabetic()) {
            region = format!("{kind}/");
            kind = parts.next()?;
        }
        let id = parts.next_back()?;
        if id.is_empty() || id.len() > 20 || !id.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let url = format!("{APPLE}{region}{kind}/{id}");
        match kind {
            "song" => Some(Self::Song(url)),
            "album" => Some(Self::Album(url)),
            _ => None,
        }
    }

    fn resolve(&self) -> Result<Catalog> {
        let url = match self {
            Self::Song(url) | Self::Album(url) => url,
        };
        let page = fetch(url)?;
        Ok(Catalog {
            artist: artist_link(&page),
            album: match self {
                Self::Song(_) => album_link(&page),
                Self::Album(_) => Some(url.clone()),
            },
            // For a direct album link we already have the playlist page.
            master: matches!(self, Self::Album(_)).then(|| playlist(&page)),
        })
    }
}

#[derive(Clone)]
struct Catalog {
    artist: Option<String>,
    album: Option<String>,
    master: Option<Option<String>>,
}

fn artist_link(page: &str) -> Option<String> {
    let (_, tail) = page.split_once(r#"property="music:musician" content=""#)?;
    let path = tail.split('"').next()?.strip_prefix(APPLE)?;
    let (region, artist) = path.split_once("/artist/")?;
    let id = artist.rsplit('/').next()?;
    if region.len() != 2
        || !region.bytes().all(|c| c.is_ascii_alphabetic())
        || id.is_empty()
        || !id.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some(format!("{APPLE}{region}/artist/{id}"))
}

pub fn preview_cover(track: &crate::media::Track) -> Option<RgbImage> {
    if !track.art_url.is_empty()
        && let Ok(image) = crate::media::cover(&track.art_url)
    {
        return Some(image);
    }
    let (Source::Album(url) | Source::Song(url)) = track.source.as_ref()?;
    let image = thumbnail_from_page(&fetch(url).ok()?)?;
    crate::media::cover(&image).ok()
}

fn thumbnail_from_page(page: &str) -> Option<String> {
    let (_, tail) = page.split_once(r#"property="og:image" content=""#)?;
    let image = tail.split('"').next()?;
    thumbnail_url(image, "192x192bb.jpg")
}

fn thumbnail_url(image: &str, size: &str) -> Option<String> {
    let (host, path) = image.strip_prefix("https://")?.split_once('/')?;
    if !host.ends_with(".mzstatic.com")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || !path.starts_with("image/thumb/")
    {
        return None;
    }
    Some(format!("{}/{size}", image.rsplit_once('/')?.0))
}

#[derive(Deserialize)]
struct ArtistLogo {
    dictionary: LogoImage,
}

#[derive(Deserialize)]
struct LogoImage {
    url: String,
}

fn wordmark_url(page: &str) -> Option<String> {
    let (_, value) = page.split_once(r#""artistLogo":"#)?;
    let logo = ArtistLogo::deserialize(&mut serde_json::Deserializer::from_str(value)).ok()?;
    thumbnail_url(&logo.dictionary.url, "400x400bb.png")
}

pub(crate) fn overlay_wordmark(photo: &mut RgbImage, mut logo: RgbaImage) {
    // Trim transparent padding before fitting the mark near the bottom.
    let (mut left, mut top) = logo.dimensions();
    let (mut right, mut bottom) = (0, 0);
    let mut transparent = false;
    let (mut light, mut weight) = (0u64, 0u64);
    for (x, y, pixel) in logo.enumerate_pixels_mut() {
        let [r, g, b, a] = pixel.0.map(u64::from);
        transparent |= a == 0;
        if a > 12 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
            light += (3 * r + 6 * g + b) * a;
            weight += a;
        }
        // Premultiply before filtering so transparent pixels don't leave dark edges.
        for channel in &mut pixel.0[..3] {
            *channel = ((u64::from(*channel) * a + 127) / 255) as u8;
        }
    }
    if !transparent || weight == 0 {
        return;
    }
    let cropped = imageops::crop_imm(&logo, left, top, right - left + 1, bottom - top + 1);
    let (w, h) = photo.dimensions();
    let scale =
        ((w - 4) as f32 / cropped.width() as f32).min((h * 3 / 8) as f32 / cropped.height() as f32);
    let mark = imageops::resize(
        &*cropped,
        ((cropped.width() as f32 * scale).round() as u32).max(1),
        ((cropped.height() as f32 * scale).round() as u32).max(1),
        imageops::FilterType::Triangle,
    );
    let x = (w - mark.width()) / 2;
    let y = h - mark.height() - 5;
    // Fade towards black behind light marks and towards white behind dark ones.
    let shade = if light >= 1280 * weight { 0 } else { 255 };
    for (col, row, pixel) in photo.enumerate_pixels_mut() {
        let fade = (row + 12).saturating_sub(y).min(20) * 8;
        for c in &mut pixel.0 {
            *c = ((u32::from(*c) * (255 - fade) + shade * fade) / 255) as u8;
        }
        if col >= x
            && row >= y
            && let Some(src) = mark.get_pixel_checked(col - x, row - y)
        {
            for (dest, ink) in pixel.0.iter_mut().zip(src.0) {
                let bg = u16::from(*dest) * u16::from(255 - src[3]) / 255;
                *dest = ink.saturating_add(bg as u8);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Portrait {
    pub id: u64,
    pub name: Option<String>,
    pub image: RgbImage,
}

fn portrait(artist: &str) -> Result<Portrait> {
    let page = fetch(artist)?;
    let url = thumbnail_from_page(&page).context("No artist image")?;
    let mut photo = crate::media::cover(&url)?;
    if let Some(url) = wordmark_url(&page)
        && let Ok(logo) = crate::media::artwork_image(&url)
    {
        overlay_wordmark(&mut photo, logo.into_rgba8());
    }
    let id = artist
        .rsplit('/')
        .next()
        .context("Missing artist ID")?
        .parse()?;
    let name = page
        .split_once(r#""artistName":"#)
        .and_then(|(_, value)| {
            String::deserialize(&mut serde_json::Deserializer::from_str(value)).ok()
        })
        .filter(|name| !name.trim().is_empty());
    Ok(Portrait {
        id,
        name,
        image: photo,
    })
}

fn album_link(page: &str) -> Option<String> {
    let (_, tail) = page.split_once(r#"property="music:album" content=""#)?;
    match Source::parse(tail.split('"').next()?)? {
        Source::Album(url) => Some(url),
        _ => None,
    }
}

fn curl(url: &str, limit: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "-fsSL",
        "--globoff",
        "--proto",
        "=https",
        "--max-time",
        "8",
        "--max-filesize",
        limit,
        "--",
        url,
    ]);
    cmd
}

fn fetch(url: &str) -> Result<String> {
    let output = curl(url, "4194304").output()?;
    ensure!(output.status.success(), "Apple artwork lookup failed");
    Ok(String::from_utf8(output.stdout)?)
}

#[derive(Deserialize)]
struct Square {
    video: String,
}

fn playlist(page: &str) -> Option<String> {
    let (_, value) = page.split_once(r#""motionDetailSquare":"#)?;
    let square = Square::deserialize(&mut serde_json::Deserializer::from_str(value)).ok()?;
    valid_playlist(&square.video).then_some(square.video)
}

fn valid_playlist(url: &str) -> bool {
    url.starts_with(VIDEO) && url.ends_with(".m3u8")
}

fn rendition(master: &str) -> Option<&str> {
    master
        .lines()
        .zip(master.lines().skip(1))
        .filter_map(|(tag, url)| {
            let fields = tag.strip_prefix("#EXT-X-STREAM-INF:")?;
            if !valid_playlist(url)
                || !fields.contains("VIDEO-RANGE=SDR")
                || !fields.contains("CODECS=\"avc1.")
                || fields.contains("AUDIO=")
            {
                return None;
            }
            let bandwidth = fields
                .split(',')
                .find_map(|s| s.strip_prefix("BANDWIDTH="))?
                .parse::<u64>()
                .ok()?;
            Some((bandwidth, url))
        })
        .min_by_key(|(rate, _)| *rate)
        .map(|(_, url)| url)
}

fn video_file(url: &str, list: &str) -> Option<String> {
    let mut segments = list
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    let file = segments.next()?;
    if !file.ends_with(".mp4")
        || !file.contains("_Anull_video_")
        || !file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        || segments.any(|other| other != file)
        || list.contains("#EXT-X-KEY")
    {
        return None;
    }
    Some(format!("{}/{file}", url.rsplit_once('/')?.0))
}

fn decode(url: &str) -> Result<Frames> {
    let mut download = curl(url, "8388608")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let input = download.stdout.take().unwrap();
    let result = Command::new("timeout")
        .args([
            "15",
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-protocol_whitelist",
            "pipe",
            "-threads",
            "1",
            "-f",
            "mov",
            "-i",
            "pipe:0",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &format!("fps={FPS},scale={SIDE}:{SIDE}:flags=area"),
            "-frames:v",
            "300",
            "-threads",
            "1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(input)
        .output();
    let status = download.wait()?;
    let output = result?;
    ensure!(
        status.success() && output.status.success(),
        "Artwork decode failed"
    );
    let frames: Vec<_> = output
        .stdout
        .as_chunks::<{ (SIDE * SIDE * 3) as usize }>()
        .0
        .iter()
        .filter_map(|data| RgbImage::from_raw(SIDE, SIDE, data.to_vec()))
        .collect();
    ensure!(frames.len() > 1, "No animation");
    Ok(frames.into())
}

fn load(album: &str, cached: Option<Option<String>>) -> Result<Option<Frames>> {
    let master = match cached {
        Some(master) => master,
        None => playlist(&fetch(album)?),
    };
    let Some(master) = master else {
        return Ok(None);
    };
    let variants = fetch(&master)?;
    let url = rendition(&variants).context("No compatible rendition")?;
    let file = video_file(url, &fetch(url)?).context("Unsupported artwork layout")?;
    decode(&file).map(Some)
}

type Request = (Source, mpsc::Sender<Portrait>);

pub struct Worker {
    requests: mpsc::Sender<Option<Request>>,
    results: mpsc::Receiver<(Source, Frames)>,
    portrait: Option<mpsc::Receiver<Portrait>>,
    album_ids: mpsc::Receiver<(Source, u64)>,
}

impl Worker {
    pub fn start() -> Self {
        let (requests, jobs) = mpsc::channel::<Option<Request>>();
        let (results, rx) = mpsc::channel();
        let (ids, album_ids) = mpsc::channel();
        // Keep slow artist pages independent of the motion artwork pipeline.
        let (artists, lookups) = mpsc::channel::<(mpsc::Sender<Portrait>, String)>();
        thread::spawn(move || {
            let mut cache: VecDeque<(String, Portrait)> = VecDeque::new();
            while let Ok(job) = lookups.recv() {
                let (reply, artist) = lookups.try_iter().last().unwrap_or(job);
                let image = if let Some((_, image)) = cache.iter().find(|(url, _)| url == &artist) {
                    image.clone()
                } else {
                    let Ok(image) = portrait(&artist) else {
                        continue;
                    };
                    cache.push_front((artist, image.clone()));
                    cache.truncate(32);
                    image
                };
                let _ = reply.send(image);
            }
        });
        thread::spawn(move || {
            let mut albums: VecDeque<(String, Option<Frames>)> = VecDeque::new();
            let mut songs = VecDeque::new();
            while let Ok(job) = jobs.recv() {
                let Some((source, reply)) = jobs.try_iter().last().unwrap_or(job) else {
                    continue;
                };
                let catalog = match songs.iter().find(|(key, _)| key == &source) {
                    Some((_, catalog)) => Catalog::clone(catalog),
                    None => {
                        let Ok(catalog) = source.resolve() else {
                            continue;
                        };
                        songs.push_front((source.clone(), catalog.clone()));
                        songs.truncate(64);
                        catalog
                    }
                };
                match catalog.artist {
                    Some(artist) => {
                        let _ = artists.send((reply, artist));
                    }
                    None => drop(reply),
                }
                let Some(album) = catalog.album else { continue };
                // A static cover can still link to an album without motion artwork.
                if let Some(id) = album.rsplit('/').next().and_then(|id| id.parse().ok()) {
                    let _ = ids.send((source.clone(), id));
                }
                let frames = if let Some((_, frames)) = albums.iter().find(|(key, _)| key == &album)
                {
                    frames.clone()
                } else {
                    let Ok(frames) = load(&album, catalog.master) else {
                        continue;
                    };
                    albums.push_front((album, frames.clone()));
                    albums.truncate(3);
                    frames
                };
                if let Some(frames) = frames
                    && results.send((source, frames)).is_err()
                {
                    break;
                }
            }
        });
        Self {
            requests,
            results: rx,
            album_ids,
            portrait: None,
        }
    }

    pub fn request(&mut self, source: Option<Source>) {
        // A per-track channel closes on any lookup failure or skipped job.
        // Replacing the receiver also discards late results after a track change.
        self.portrait = None;
        let job = source.map(|source| {
            let (reply, rx) = mpsc::channel();
            self.portrait = Some(rx);
            (source, reply)
        });
        let _ = self.requests.send(job);
    }

    pub fn take_album_id(&self, active: Option<&Source>) -> Option<u64> {
        self.album_ids
            .try_iter()
            .filter(|(source, _)| Some(source) == active)
            .last()
            .map(|(_, id)| id)
    }

    pub fn take_portrait(&mut self) -> Option<Portrait> {
        let result = self.portrait.as_ref()?.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.portrait = None;
        result.ok()
    }

    pub fn portrait_pending(&self) -> bool {
        self.portrait.is_some()
    }

    pub fn take(&self, active: Option<&Source>) -> Option<Frames> {
        self.results
            .try_iter()
            .filter(|(source, _)| Some(source) == active)
            .last()
            .map(|(_, frames)| frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_only_catalog_links_and_square_art() {
        let song = "https://music.apple.com/song/123";
        assert_eq!(Source::parse(song), Some(Source::Song(song.into())));
        assert!(Source::parse("https://music.apple.com.example.org/song/123").is_none());
        assert_eq!(album_link(r#"<meta property="music:album" content="https://music.apple.com/lv/album/name/45?i=123">"#).as_deref(),Some("https://music.apple.com/lv/album/45"));
        assert!(playlist(r#""motionDetailTall":{"video":"x"}"#).is_none());
        let url = format!("{VIDEO}art.m3u8");
        let page = format!(r#""motionDetailSquare":{{"video":"{url}"}},"other":0"#);
        assert_eq!(playlist(&page), Some(url));
    }

    #[test]
    fn selects_small_silent_rendition_and_rejects_other_files() {
        let tag = r#"#EXT-X-STREAM-INF:VIDEO-RANGE=SDR,CODECS="avc1.42",BANDWIDTH="#;
        let list = format!(
            "{tag}1000\n{VIDEO}large.m3u8\n{tag}500\n{VIDEO}small.m3u8\n{tag}100,AUDIO=group\n{VIDEO}audio.m3u8"
        );
        let url = rendition(&list).unwrap();
        assert_eq!(url, format!("{VIDEO}small.m3u8"));
        assert!(video_file(url, "../a_Anull_video_x.mp4").is_none());
        assert!(video_file(url, "#EXT-X-KEY:METHOD=AES-128\na_Anull_video_x.mp4").is_none());
        assert!(video_file(url, "a_Anull_video_x.mp4\na_Anull_video_x.mp4").is_some());
    }

    #[test]
    fn wordmark_uses_apple_png_and_handles_missing_logos() {
        let page = r#"{"artistLogo":{"dictionary":{"url":"https://is1-ssl.mzstatic.com/image/thumb/id/{w}x{h}{c}.{f}"}}}"#;
        assert_eq!(
            wordmark_url(page).as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/id/400x400bb.png")
        );
        assert!(wordmark_url(r#"{"artistLogo":null}"#).is_none());
        assert!(wordmark_url(&page.replace("is1-ssl.mzstatic.com", "example.org")).is_none());
    }

    #[test]
    fn wordmark_fits_bottom_area_and_skips_opaque_or_empty_images() {
        let original = RgbImage::from_pixel(96, 96, image::Rgb([140; 3]));
        let mut photo = original.clone();
        let mut logo = RgbaImage::new(120, 50);
        overlay_wordmark(&mut photo, logo.clone());
        overlay_wordmark(
            &mut photo,
            RgbaImage::from_pixel(120, 50, image::Rgba([255; 4])),
        );
        assert_eq!(photo, original);
        for y in 10..40 {
            for x in 15..105 {
                logo.put_pixel(x, y, image::Rgba([234, 222, 210, 255]));
            }
        }
        overlay_wordmark(&mut photo, logo);
        assert_eq!(photo.get_pixel(48, 40), original.get_pixel(48, 40));
        assert_eq!(photo.get_pixel(2, 80).0, [234, 222, 210]);
        assert_eq!(photo.get_pixel(48, 80).0, [234, 222, 210]);
        assert!(photo.get_pixel(1, 80)[0] < 140);
    }

    #[test]
    fn resolves_primary_artist_and_rejects_unrelated_images() {
        let page = r#"<meta property="music:musician" content="https://music.apple.com/lv/artist/first/123"><meta property="music:musician" content="https://music.apple.com/lv/artist/second/456">"#;
        assert_eq!(
            artist_link(page).as_deref(),
            Some("https://music.apple.com/lv/artist/123")
        );
        assert!(artist_link("no artist").is_none());
        assert!(
            thumbnail_from_page(
                r#"property="og:image" content="https://example.org/image/thumb/test.jpg""#
            )
            .is_none()
        );
        assert_eq!(thumbnail_from_page(r#"property="og:image" content="https://is1-ssl.mzstatic.com/image/thumb/artist/1200x630cw.png""#).as_deref(),Some("https://is1-ssl.mzstatic.com/image/thumb/artist/192x192bb.jpg"));
    }

    #[test]
    #[ignore = "requires Apple Music network access and curl"]
    fn live_artist_portrait() -> Result<()> {
        let source = Source::parse("https://music.apple.com/song/1725878242").unwrap();
        let artist = source.resolve()?.artist.context("No artist link")?;
        let page = fetch(&artist)?;
        let plain = crate::media::cover(&thumbnail_from_page(&page).context("No portrait")?)?;
        let portrait = portrait(&artist)?;
        assert_eq!(portrait.id, 412778295);
        let image = portrait.image;
        if wordmark_url(&page).is_some() {
            assert!(plain != image, "Wordmark did not render");
            assert_eq!(plain.get_pixel(48, 24), image.get_pixel(48, 24));
            eprintln!("Verified artist wordmark overlay");
        }
        assert_eq!(image.dimensions(), (96, 96));
        Ok(())
    }

    #[test]
    fn ignores_previous_song_results() {
        let (tx, results) = mpsc::channel();
        let (requests, jobs) = mpsc::channel();
        let (ids, album_ids) = mpsc::channel();
        let mut worker = Worker {
            album_ids,
            requests,
            results,
            portrait: None,
        };
        ids.send((Source::Song("old".into()), 123)).unwrap();
        assert_eq!(
            worker.take_album_id(Some(&Source::Song("new".into()))),
            None
        );
        worker.request(Some(Source::Song("old".into())));
        let (_, old) = jobs.recv().unwrap().unwrap();
        worker.request(Some(Source::Song("new".into())));
        let (_, new) = jobs.recv().unwrap().unwrap();
        let image = Portrait {
            id: 1,
            name: None,
            image: RgbImage::new(96, 96),
        };
        assert!(old.send(image.clone()).is_err());
        assert!(worker.take_portrait().is_none());
        assert!(worker.portrait_pending());
        drop(new);
        assert!(worker.take_portrait().is_none());
        assert!(!worker.portrait_pending());
        worker.request(Some(Source::Song("retry".into())));
        jobs.recv().unwrap().unwrap().1.send(image).unwrap();
        assert_eq!(worker.take_portrait().unwrap().id, 1);
        assert!(!worker.portrait_pending());
        tx.send((
            Source::Song("old".into()),
            Arc::from([RgbImage::new(58, 58)]),
        ))
        .unwrap();
        assert!(worker.take(Some(&Source::Song("new".into()))).is_none());
    }

    #[test]
    #[ignore = "requires Apple Music network access, curl and FFmpeg"]
    fn live_square_cover() -> Result<()> {
        let source = Source::parse("https://music.apple.com/song/1725878242").unwrap();
        let catalog = source.resolve()?;
        let frames = load(&catalog.album.context("No album")?, catalog.master)?
            .context("No square artwork")?;
        assert!(frames.iter().any(|frame| frame != &frames[0]));
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let track = crate::media::Track {
            title: "Scrolling title during motion artwork playback".into(),
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let mut view = crate::infobar::NowPlaying::new(&font, &track, start)?;
        let count = frames.len();
        view.animate(frames, start);
        for i in 0..count {
            let time = start + std::time::Duration::from_millis(i as u64 * 100);
            assert!(view.frame(time)?.is_some());
        }
        eprintln!(
            "{count} frames at {FPS} fps, mean render time {:?}",
            start.elapsed() / count as u32
        );
        Ok(())
    }
}
