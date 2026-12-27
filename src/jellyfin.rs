// SPDX-License-Identifier: MPL-2.0
//! Local Jellyfin sessions. Network and keyring operations stay off the HID loop.
use crate::{action::Control, media::Status};
use anyhow::{Context, Result, ensure};
use image::RgbImage;
use reqwest::{
    blocking::{Client, RequestBuilder},
    header::AUTHORIZATION,
    redirect::Policy,
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const SERVER: &str = "http://127.0.0.1:8096";
const AUTH: &str = r#"MediaBrowser Client="Deckium", Device="Stream Deck Neo", DeviceId="deckium-neo-local", Version="0.1.0""#;
const KEY: [&str; 4] = ["application", "deckium", "server", SERVER];
const SECOND: u64 = 10_000_000;

fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(4))
        .build()?)
}

fn request(client: &Client, path: &str, post: bool, token: Option<&str>) -> RequestBuilder {
    let url = format!("{SERVER}{path}");
    let req = if post {
        client.post(url)
    } else {
        client.get(url)
    };
    let auth = match token {
        Some(token) => format!(r#"{AUTH}, Token="{token}""#),
        None => AUTH.to_owned(),
    };
    req.header(AUTHORIZATION, auth)
}

fn read_json(req: RequestBuilder) -> Result<Value> {
    let response = req.send().map_err(|e| e.without_url())?;
    ensure!(
        response.status().is_success(),
        "Jellyfin returned {}",
        response.status()
    );
    Ok(serde_json::from_reader(response.take(4 * 1024 * 1024))?)
}

fn store(credentials: &Value) -> Result<()> {
    let mut child = Command::new("secret-tool")
        .args(["store", "--label=Deckium Jellyfin"])
        .args(KEY)
        .stdin(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("No keyring input")?
        .write_all(credentials.to_string().as_bytes())?;
    ensure!(
        child.wait()?.success(),
        "Could not save Jellyfin login in the desktop keyring"
    );
    Ok(())
}

pub fn pair(display: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    let client = client()?;
    let init = read_json(request(&client, "/QuickConnect/Initiate", true, None))?;
    let secret = init["Secret"].as_str().context("No Quick Connect secret")?;
    let code = init["Code"].as_str().context("No Quick Connect code")?;
    ensure!(
        !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()),
        "Invalid pairing code"
    );
    display(code)?;
    println!("Enter the code on the InfoBar in Jellyfin → Settings → Quick Connect.");
    let start = Instant::now();
    let encoded = percent_encoding::utf8_percent_encode(secret, percent_encoding::NON_ALPHANUMERIC);
    let path = format!("/QuickConnect/Connect?secret={encoded}");
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(180),
            "Jellyfin pairing timed out"
        );
        thread::sleep(Duration::from_secs(3));
        if read_json(request(&client, &path, false, None))?["Authenticated"] == true {
            break;
        }
    }
    let login = read_json(
        request(&client, "/Users/AuthenticateWithQuickConnect", true, None)
            .json(&json!({"Secret":secret})),
    )?;
    let token = login["AccessToken"]
        .as_str()
        .context("No Jellyfin access token")?;
    let user = login["User"]["Id"].as_str().context("No Jellyfin user")?;
    store(&json!({"token":token,"user":user}))?;
    println!("Jellyfin paired.");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Controls {
    pub remote: bool,
    pub seek: bool,
    pub subtitle: Option<i64>,
}

#[derive(Clone, PartialEq)]
enum Poster {
    Series(String),
    Movie(Option<u64>),
}

#[derive(Clone, PartialEq)]
pub struct Video {
    session: String,
    item: String,
    poster: Option<Poster>,
    next_source: Option<EpisodeSource>,
    next: Option<Arc<Episode>>,
    poster_art: Option<Arc<RgbImage>>,
    pub status: Status,
    pub title: String,
    pub subtitle: String,
    pub position: u64,
    pub duration: u64,
    pub cover: Option<Arc<RgbImage>>,
    pub controls: Controls,
}

#[derive(Clone, PartialEq)]
enum EpisodeSource {
    Queue(String),
    Series { series: String, current: String },
}

fn episode_source(session: &Value) -> Option<EpisodeSource> {
    let item = &session["NowPlayingItem"];
    if item["Type"] != "Episode" || session["PlayState"]["RepeatMode"] == "RepeatOne" {
        return None;
    }
    let current = item["Id"].as_str()?;
    let queue = session["NowPlayingQueue"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if queue.is_empty() {
        return Some(EpisodeSource::Series {
            series: item["SeriesId"].as_str()?.into(),
            current: current.into(),
        });
    }
    // A nonempty queue is authoritative, even at its final entry.
    let index = session["PlaylistItemId"]
        .as_str()
        .and_then(|id| {
            queue
                .iter()
                .position(|q| q["PlaylistItemId"] == id && q["Id"] == current)
        })
        .or_else(|| queue.iter().position(|q| q["Id"] == current))?;
    let next = queue.get(index + 1)?["Id"].as_str()?;
    (next != current).then(|| EpisodeSource::Queue(next.into()))
}

#[derive(PartialEq)]
pub struct Episode {
    id: String,
    title: String,
    subtitle: String,
    cover: Option<RgbImage>,
}

impl Episode {
    pub fn frame(&self, font: &ab_glyph::FontRef) -> Result<Vec<u8>> {
        crate::infobar::next_up(font, &self.title, &self.subtitle, self.cover.as_ref(), "▶")
    }
}

fn episode(
    client: &Client,
    token: &str,
    user: &str,
    source: &EpisodeSource,
) -> Result<Option<Episode>> {
    let path = match source {
        EpisodeSource::Queue(id) => format!("/Items/{id}?userId={user}"),
        EpisodeSource::Series { series, current } => format!(
            "/Shows/{series}/Episodes?userId={user}&startItemId={current}&limit=2&isMissing=false"
        ),
    };
    let data = read_json(request(client, &path, false, Some(token)))?;
    let item = match source {
        EpisodeSource::Queue(id) if data["Id"] == *id => &data,
        EpisodeSource::Series { current, .. } if data["Items"][0]["Id"] == *current => {
            &data["Items"][1]
        }
        _ => return Ok(None),
    };
    if item["Type"] != "Episode" {
        return Ok(None);
    }
    let id = item["Id"].as_str().context("Missing episode ID")?;
    let title = item["Name"].as_str().context("Missing episode title")?;
    let series = item["SeriesName"].as_str().unwrap_or("Jellyfin");
    let subtitle = match (
        item["ParentIndexNumber"].as_u64(),
        item["IndexNumber"].as_u64(),
    ) {
        (Some(s), Some(e)) => format!("S{s:02}E{e:02} · {series}"),
        _ => series.to_string(),
    };
    Ok(Some(Episode {
        id: id.into(),
        title: title.into(),
        subtitle,
        cover: artwork(client, token, id).ok(),
    }))
}

#[derive(Default)]
pub struct Preview {
    active: Option<(Arc<Episode>, Instant, Instant)>,
}

impl Preview {
    pub fn current(&mut self, video: Option<&Video>, now: Instant) -> Option<Arc<Episode>> {
        use crate::next_up::{GAP, MIN_VISIBLE, PREVIEW_MS};
        match video {
            Some(v) if v.status == Status::Paused => self.active = None,
            Some(v)
                if self
                    .active
                    .as_ref()
                    .is_some_and(|(ep, _, _)| ep.id == v.item) =>
            {
                let (_, start, until) = self.active.as_mut().unwrap();
                *until = *start + MIN_VISIBLE;
            }
            Some(v)
                if v.duration > 0
                    && v.duration.saturating_sub(v.position) <= PREVIEW_MS / 1000
                    && v.next.is_some() =>
            {
                let next = v.next.as_ref().unwrap();
                let start = self
                    .active
                    .as_ref()
                    .filter(|(ep, _, _)| ep.id == next.id)
                    .map_or(now, |(_, start, _)| *start);
                self.active = Some((next.clone(), start, (now + GAP).max(start + MIN_VISIBLE)));
            }
            Some(_) => self.active = None,
            None => (),
        }
        if self
            .active
            .as_ref()
            .is_some_and(|(_, _, until)| now >= *until)
        {
            self.active = None;
        }
        self.active.as_ref().map(|(ep, _, _)| ep.clone())
    }
}

fn select(sessions: &Value, user: &str) -> Option<Video> {
    let session = sessions
        .as_array()?
        .iter()
        .filter(|s| {
            s["UserId"] == user
                && s["IsActive"] != false
                && s["NowPlayingItem"]["MediaType"] == "Video"
                && s["Id"].is_string()
                && s["NowPlayingItem"]["Id"].is_string()
        })
        .max_by_key(|s| {
            (
                s["PlayState"]["IsPaused"] != true,
                s["LastPlaybackCheckIn"].as_str(),
            )
        })?;
    let item = &session["NowPlayingItem"];
    let state = &session["PlayState"];
    let name = item["Name"].as_str().unwrap_or("Jellyfin");
    let (title, subtitle) = if let Some(series) = item["SeriesName"].as_str() {
        let episode = match (
            item["ParentIndexNumber"].as_u64(),
            item["IndexNumber"].as_u64(),
        ) {
            (Some(s), Some(e)) => format!("S{s:02}E{e:02} · {name}"),
            _ => name.to_owned(),
        };
        (series, episode)
    } else {
        (
            name,
            item["ProductionYear"]
                .as_u64()
                .map_or_else(|| "Jellyfin".into(), |year| format!("Movie · {year}")),
        )
    };
    let remote =
        session["SupportsRemoteControl"] == true || session["SupportsMediaControl"] == true;
    let next_subtitle = if remote
        && session["SupportedCommands"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c == "SetSubtitleStreamIndex"))
    {
        let current = state["SubtitleStreamIndex"].as_i64().unwrap_or(-1);
        let tracks: Vec<_> = item["MediaStreams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["Type"] == "Subtitle")
            .filter_map(|s| s["Index"].as_i64())
            .collect();
        (!tracks.is_empty()).then(|| tracks.into_iter().find(|&i| i > current).unwrap_or(-1))
    } else {
        None
    };
    Some(Video {
        session: session["Id"].as_str()?.into(),
        item: item["Id"].as_str()?.into(),
        next_source: episode_source(session),
        next: None,
        poster: if item["Type"] == "Movie" {
            Some(Poster::Movie(item["ProductionYear"].as_u64()))
        } else {
            item["SeriesId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(|id| Poster::Series(id.into()))
        },
        poster_art: None,
        status: if state["IsPaused"] == true {
            Status::Paused
        } else {
            Status::Playing
        },
        title: title.into(),
        subtitle,
        position: state["PositionTicks"].as_u64().unwrap_or(0) / SECOND,
        duration: item["RunTimeTicks"].as_u64().unwrap_or(0) / SECOND,
        cover: None,
        controls: Controls {
            remote,
            seek: remote && state["CanSeek"] == true,
            subtitle: next_subtitle,
        },
    })
}

fn image(client: &Client, token: &str, id: &str, rendition: &str) -> Result<image::DynamicImage> {
    let response = request(
        client,
        &format!("/Items/{id}/Images/{rendition}"),
        false,
        Some(token),
    )
    .send()?
    .error_for_status()?;
    let mut data = Vec::new();
    response.take(1024 * 1024).read_to_end(&mut data)?;
    crate::media::decode_image(data)
}

fn artwork(client: &Client, token: &str, id: &str) -> Result<RgbImage> {
    Ok(image(
        client,
        token,
        id,
        "Primary?maxWidth=192&maxHeight=192&format=Jpg",
    )?
    .resize_to_fill(96, 96, image::imageops::FilterType::Triangle)
    .into_rgb8())
}

fn marked_poster(client: &Client, token: &str, id: &str, mut poster: RgbImage) -> RgbImage {
    if let Ok(logo) = image(
        client,
        token,
        id,
        "Logo?maxWidth=384&maxHeight=192&format=Png",
    ) {
        crate::motion::overlay_wordmark(&mut poster, logo.into_rgba8());
    }
    poster
}

#[derive(Clone, Copy)]
pub enum CommandKey {
    Media(Control),
    Subtitles,
}

impl Video {
    pub fn same_item(&self, other: &Self) -> bool {
        self.session == other.session && self.item == other.item && self.poster == other.poster
    }

    pub fn poster_id(&self) -> Option<&str> {
        match self.poster.as_ref()? {
            Poster::Series(id) => Some(id),
            Poster::Movie(_) => Some(&self.item),
        }
    }

    pub fn article_search(&self) -> String {
        match self.poster.as_ref() {
            Some(Poster::Movie(Some(year))) => format!("{} {year} film", self.title),
            Some(Poster::Movie(None)) => format!("{} film", self.title),
            _ => format!("{} TV series", self.title),
        }
    }

    pub fn key_artwork(&self) -> Option<&RgbImage> {
        self.poster_art.as_deref().or(self.cover.as_deref())
    }

    pub fn preferred(&self, music: Status) -> bool {
        self.status == Status::Playing || music != Status::Playing
    }

    fn command(&self, key: CommandKey) -> Option<(String, Option<Value>)> {
        if !self.controls.remote {
            return None;
        }
        let base = format!("/Sessions/{}", self.session);
        match key {
            CommandKey::Media(Control::PlayPause) => {
                Some((format!("{base}/Playing/PlayPause"), None))
            }
            CommandKey::Media(control) if self.controls.seek => {
                let pos = match control {
                    Control::Previous => self.position.saturating_sub(10),
                    _ => self.position.saturating_add(30).min(if self.duration == 0 {
                        u64::MAX
                    } else {
                        self.duration
                    }),
                };
                Some((
                    format!(
                        "{base}/Playing/Seek?seekPositionTicks={}",
                        pos.saturating_mul(SECOND)
                    ),
                    None,
                ))
            }
            CommandKey::Subtitles => Some((
                format!("{base}/Command"),
                Some(
                    json!({"Name":"SetSubtitleStreamIndex","Arguments":{"Index":self.controls.subtitle?.to_string()}}),
                ),
            )),
            _ => None,
        }
    }
}

pub struct Worker {
    commands: mpsc::SyncSender<(String, Option<Value>)>,
    updates: mpsc::Receiver<Option<Video>>,
    reported: Option<Video>,
    resuming: Option<(Video, Instant)>,
}

impl Worker {
    pub fn start() -> Self {
        let (commands, rx) = mpsc::sync_channel(8);
        let (tx, updates) = mpsc::channel();
        thread::spawn(move || {
            if let Err(e) = watch(rx, tx) {
                eprintln!("Jellyfin unavailable: {e:#}");
            }
        });
        Self {
            commands,
            updates,
            reported: None,
            resuming: None,
        }
    }

    // Browser MPRIS can report Playing before the server acknowledges PlayPause.
    // Keep the optimistic frame separate so a failed resume can revert on timeout.
    pub fn current(&mut self, now: Instant) -> Option<&Video> {
        for update in self.updates.try_iter() {
            if let Some((pending, _)) = &self.resuming
                && let Some(v) = &update
                && (v.status == Status::Playing
                    || v.session != pending.session
                    || v.item != pending.item)
            {
                self.resuming = None;
            }
            self.reported = update;
        }
        if self
            .resuming
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.resuming = None;
        }
        self.resuming
            .as_ref()
            .map(|(video, _)| video)
            .or(self.reported.as_ref())
    }

    pub fn send(&mut self, video: &Video, key: CommandKey, now: Instant) -> Result<()> {
        if let Some(path) = video.command(key) {
            self.commands
                .try_send(path)
                .context("Sending Jellyfin control")?;
            if matches!(key, CommandKey::Media(Control::PlayPause)) {
                self.resuming = (video.status == Status::Paused).then(|| {
                    let mut playing = video.clone();
                    playing.status = Status::Playing;
                    (playing, now + Duration::from_secs(3))
                });
            }
        }
        Ok(())
    }
}

fn credentials() -> Result<Option<Value>> {
    let result = Command::new("secret-tool")
        .arg("lookup")
        .args(KEY)
        .output()?;
    if !result.status.success() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_slice(&result.stdout)?))
}

// Called by the Wikipedia worker only after the second press.
pub fn item_imdb(item: &str) -> Option<String> {
    let login = credentials().ok()??;
    let token = login["token"].as_str()?;
    let user = login["user"].as_str()?;
    let path = format!("/Items/{item}?userId={user}");
    let data = read_json(request(&client().ok()?, &path, false, Some(token))).ok()?;
    let id = data["ProviderIds"]["Imdb"].as_str()?;
    let digits = id.strip_prefix("tt")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_owned())
}

fn watch(
    rx: mpsc::Receiver<(String, Option<Value>)>,
    tx: mpsc::Sender<Option<Video>>,
) -> Result<()> {
    let Some(credentials) = credentials()? else {
        return Ok(());
    };
    let token = credentials["token"].as_str().context("Missing token")?;
    let user = credentials["user"].as_str().context("Missing user")?;
    let client = client()?;
    let mut cached = None;
    let mut cached_poster = None;
    let mut cached_episode = None;
    let mut failures = 0;
    loop {
        let sessions = read_json(request(&client, "/Sessions", false, Some(token)));
        let wait = match sessions {
            Ok(data) => {
                failures = 0;
                let mut video = select(&data, user);
                if let Some(v) = &mut video {
                    let (id, cover) = cached.get_or_insert_with(|| (String::new(), None));
                    if *id != v.item {
                        *id = v.item.clone();
                        *cover = artwork(&client, token, id).ok().map(Arc::new);
                    }
                    v.cover = cover.clone();
                    if v.duration > 0
                        && v.duration.saturating_sub(v.position) <= 20
                        && let Some(source) = &v.next_source
                    {
                        if cached_episode.as_ref().is_none_or(|(key, _)| key != source) {
                            cached_episode = Some((
                                source.clone(),
                                episode(&client, token, user, source)
                                    .ok()
                                    .flatten()
                                    .map(Arc::new),
                            ));
                        }
                        v.next = cached_episode.as_ref().and_then(|(_, ep)| ep.clone());
                    } else {
                        cached_episode = None;
                    }
                    if let Some(poster_id) = v.poster_id() {
                        let (id, art) = cached_poster.get_or_insert_with(|| (String::new(), None));
                        if id != poster_id {
                            *id = poster_id.to_owned();
                            // Movies already have the original poster on the InfoBar.
                            let base = if id == &v.item {
                                v.cover.as_deref().cloned()
                            } else {
                                artwork(&client, token, id).ok()
                            };
                            *art = base
                                .map(|poster| Arc::new(marked_poster(&client, token, id, poster)));
                        }
                        v.poster_art = art.clone();
                    }
                }
                let delay = if video.is_some() { 1 } else { 2 };
                if tx.send(video).is_err() {
                    break;
                }
                delay
            }
            Err(e) => {
                failures += 1;
                if failures == 1 {
                    eprintln!("Jellyfin: {e}. If access was revoked, run --pair-jellyfin again.");
                }
                if failures == 2 && tx.send(None).is_err() {
                    break;
                }
                3
            }
        };
        match rx.recv_timeout(Duration::from_secs(wait)) {
            Ok((path, body)) => {
                let mut req = request(&client, &path, true, Some(token));
                if let Some(data) = body {
                    req = req.json(&data);
                }
                if let Err(e) = req.send().and_then(|r| r.error_for_status()) {
                    eprintln!("Jellyfin control failed: {}", e.without_url());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn episode() -> Value {
        json!({"Id":"web","UserId":"me","IsActive":true,"SupportsRemoteControl":true,
            "SupportedCommands":["SetSubtitleStreamIndex"],
            "PlayState":{"PositionTicks":50000000,"CanSeek":true,"SubtitleStreamIndex":2},
            "NowPlayingItem":{"Type":"Episode","MediaType":"Video","SeriesId":"series","SeriesName":"The Coast","Name":"Sunrise",
              "ParentIndexNumber":2,"IndexNumber":5,"Id":"episode","RunTimeTicks":300000000,
              "MediaStreams":[{"Type":"Subtitle","Index":2},{"Type":"Subtitle","Index":4}]}})
    }
    #[test]
    fn episode_preview_respects_queue_and_repeat() {
        let mut session = episode();
        assert!(matches!(
            episode_source(&session),
            Some(EpisodeSource::Series { .. })
        ));
        session["NowPlayingQueue"] = json!([{"Id":"episode"},{"Id":"other"},{"Id":"episode"}]);
        assert!(matches!(episode_source(&session),Some(EpisodeSource::Queue(id)) if id=="other"));
        session["NowPlayingQueue"][2]["PlaylistItemId"] = json!("last");
        session["PlaylistItemId"] = json!("last");
        assert!(episode_source(&session).is_none());
        session["NowPlayingQueue"] = json!([]);
        session["PlayState"]["RepeatMode"] = json!("RepeatOne");
        assert!(episode_source(&session).is_none());
        session["PlayState"]["RepeatMode"] = json!("RepeatNone");
        session["NowPlayingItem"]["Type"] = json!("Movie");
        assert!(episode_source(&session).is_none());
    }

    #[test]
    fn episode_preview_timing_and_cancellation() {
        let mut p = Preview::default();
        let now = Instant::now();
        let mut v = select(&json!([episode()]), "me").unwrap();
        v.next = Some(Arc::new(Episode {
            id: "new".into(),
            title: "Next".into(),
            subtitle: "Show".into(),
            cover: None,
        }));
        v.position = v.duration - 7;
        assert!(p.current(Some(&v), now).is_none());
        v.position += 1;
        assert!(p.current(Some(&v), now).is_some());
        v.status = Status::Paused;
        assert!(p.current(Some(&v), now).is_none());
        v.status = Status::Playing;
        assert!(p.current(Some(&v), now).is_some());
        v.position = 0;
        assert!(p.current(Some(&v), now).is_none());
        v.position = v.duration - 1;
        assert!(p.current(Some(&v), now).is_some());
        assert!(p.current(None, now + Duration::from_millis(500)).is_some());
        v.item = "new".into();
        v.position = 0;
        v.next = None;
        assert!(p.current(Some(&v), now + Duration::from_secs(1)).is_some());
        assert!(p.current(Some(&v), now + Duration::from_secs(2)).is_none());
    }

    #[test]
    #[ignore = "requires paired Jellyfin with a queued episode and thumbnail"]
    fn live_next_episode() -> Result<()> {
        let login = Command::new("secret-tool")
            .arg("lookup")
            .args(KEY)
            .output()?;
        let credentials: Value = serde_json::from_slice(&login.stdout)?;
        let token = credentials["token"].as_str().context("Missing login")?;
        let user = credentials["user"].as_str().context("Missing user")?;
        let client = client()?;
        let sessions = read_json(request(&client, "/Sessions", false, Some(token)))?;
        let v = select(&sessions, user).context("No active video")?;
        let source = v.next_source.context("No next episode")?;
        let next = super::episode(&client, token, user, &source)?.context("No episode metadata")?;
        assert!(next.cover.is_some());
        assert_ne!(next.id, v.item);
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let frame = image::load_from_memory(&next.frame(&font)?)?;
        assert_eq!((frame.width(), frame.height()), (248, 58));
        Ok(())
    }

    #[test]
    fn follows_own_playing_video_and_yields_to_music_when_paused() {
        let mut other = episode();
        other["UserId"] = json!("other");
        let mut paused = episode();
        paused["PlayState"]["IsPaused"] = json!(true);
        let mut audio = episode();
        audio["NowPlayingItem"]["MediaType"] = json!("Audio");
        let sessions = json!([other, audio, paused]);
        let v = select(&sessions, "me").unwrap();
        assert_eq!(v.status, Status::Paused);
        assert!(v.preferred(Status::Idle));
        assert!(!v.preferred(Status::Playing));
        assert!(select(&sessions, "unpaired").is_none());
        let v = select(&json!([episode(), paused]), "me").unwrap();
        assert!(v.preferred(Status::Playing));
        assert_eq!(v.subtitle, "S02E05 · Sunrise");
        assert_eq!((v.position, v.duration), (5, 30));
    }
    #[test]
    fn neo_resume_bridges_stale_server_reports_and_expires() -> Result<()> {
        let (commands, _rx) = mpsc::sync_channel(8);
        let (tx, updates) = mpsc::channel();
        let mut worker = Worker {
            commands,
            updates,
            reported: None,
            resuming: None,
        };
        let now = Instant::now();
        let playing = select(&json!([episode()]), "me").unwrap();
        let mut paused = playing.clone();
        paused.status = Status::Paused;
        let resume = CommandKey::Media(Control::PlayPause);
        worker.send(&paused, resume, now)?;
        for (ms, update) in [
            (500, Some(paused.clone())),
            (1000, None),
            (2000, Some(paused.clone())),
        ] {
            tx.send(update).unwrap();
            let video = worker.current(now + Duration::from_millis(ms)).unwrap();
            assert!(video.preferred(Status::Playing));
            assert_eq!(video.status, Status::Playing);
        }
        let later = now + Duration::from_secs(3);
        assert!(!worker.current(later).unwrap().preferred(Status::Playing));

        worker.send(&paused, resume, later)?;
        tx.send(Some(playing)).unwrap();
        worker.current(later);
        tx.send(Some(paused.clone())).unwrap();
        assert_eq!(worker.current(later).unwrap().status, Status::Paused);

        worker.send(&paused, resume, later)?;
        paused.item = "different".into();
        tx.send(Some(paused)).unwrap();
        assert_eq!(worker.current(later).unwrap().status, Status::Paused);
        Ok(())
    }

    #[test]
    fn bounds_seeks_and_cycles_subtitles() {
        let mut data = episode();
        let v = select(&json!([data]), "me").unwrap();
        for (control, ticks) in [(Control::Previous, 0), (Control::Next, 300000000)] {
            assert_eq!(
                v.command(CommandKey::Media(control)).unwrap().0,
                format!("/Sessions/web/Playing/Seek?seekPositionTicks={ticks}")
            );
        }
        assert_eq!(
            v.command(CommandKey::Subtitles).unwrap().1.unwrap()["Arguments"]["Index"],
            "4"
        );
        data["PlayState"]["SubtitleStreamIndex"] = json!(4);
        assert_eq!(
            select(&json!([data]), "me").unwrap().controls.subtitle,
            Some(-1)
        );
        data["SupportsRemoteControl"] = json!(false);
        let v = select(&json!([data]), "me").unwrap();
        assert!(v.command(CommandKey::Media(Control::PlayPause)).is_none());
        assert!(v.command(CommandKey::Subtitles).is_none());
    }
    #[test]
    fn video_keys_follow_capabilities_and_preserve_lyrics() -> Result<()> {
        use crate::{action::Action, engine::State, renderer::Renderer};
        use elgato_streamdeck::DeviceStateUpdate::ButtonDown;
        let panels = crate::config::load(None)?;
        let renderer = Renderer::new(&panels)?;
        let page = panels.iter().position(|p| p.name == "Media").unwrap();
        let music = State {
            page,
            lyrics: true,
            status: Status::Playing,
            ..Default::default()
        };
        let v = select(&json!([episode()]), "me").unwrap();
        let mut video = State {
            video: Some(v.controls),
            ..music
        };
        for key in [0, 2, 3] {
            assert_ne!(
                renderer.state_key(video, key),
                renderer.state_key(music, key)
            );
        }
        for key in [1, 4, 5, 6] {
            assert_eq!(
                renderer.state_key(video, key),
                renderer.state_key(music, key)
            );
        }
        assert!(matches!(
            video.update(ButtonDown(3), &panels),
            Some(Action::ToggleLyrics {})
        ));
        assert!(video.lyrics);
        video.video = Some(Controls {
            remote: false,
            seek: false,
            subtitle: None,
        });
        for key in 0..4 {
            assert_eq!(renderer.state_key(video, key), renderer.key(page, 7, false));
        }
        Ok(())
    }

    #[test]
    fn read_more_survives_progress_but_not_episode_changes() {
        let v = select(&json!([episode()]), "me").unwrap();
        assert_eq!(v.poster_id(), Some("series"));
        let mut next = v.clone();
        next.position += 1;
        assert!(v.same_item(&next));
        next.item = "next episode".into();
        assert!(!v.same_item(&next));
    }

    #[test]
    fn movie_read_more_uses_movie_id_and_release_year() {
        let mut session = episode();
        session["NowPlayingItem"] = json!({"Type":"Movie","Id":"film-id","MediaType":"Video","Name":"Sunrise","ProductionYear":1927});
        let v = select(&json!([session]), "me").unwrap();
        assert_eq!(v.poster_id(), Some("film-id"));
        assert_eq!(v.article_search(), "Sunrise 1927 film");
        session["NowPlayingItem"]["ProductionYear"] = Value::Null;
        let v = select(&json!([session]), "me").unwrap();
        assert_eq!(v.article_search(), "Sunrise film");
        session["NowPlayingItem"]["Type"] = json!("Video");
        assert!(
            select(&json!([session]), "me")
                .unwrap()
                .poster_id()
                .is_none()
        );
    }

    #[test]
    fn series_art_only_replaces_the_key_thumbnail() -> Result<()> {
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let mut v = select(&json!([episode()]), "me").unwrap();
        assert_eq!(v.poster_id(), Some("series"));
        v.cover = Some(Arc::new(RgbImage::new(96, 96)));
        assert_eq!(v.key_artwork(), v.cover.as_deref());
        let bar = crate::infobar::video(&font, &v)?;
        v.poster_art = Some(Arc::new(RgbImage::from_pixel(
            96,
            96,
            image::Rgb([120, 50, 80]),
        )));
        assert_eq!(v.key_artwork(), v.poster_art.as_deref());
        assert_eq!(bar, crate::infobar::video(&font, &v)?);
        Ok(())
    }

    #[test]
    #[ignore = "requires paired Jellyfin with a movie poster, transparent logo and IMDb ID"]
    fn live_movie_artwork() -> Result<()> {
        let login = credentials()?.context("Not paired")?;
        let token = login["token"].as_str().context("Missing login")?;
        let user = login["user"].as_str().context("Missing user")?;
        let client = client()?;
        let path = format!(
            "/Items?userId={user}&recursive=true&includeItemTypes=Movie&limit=50&fields=ProviderIds"
        );
        let data = read_json(request(&client, &path, false, Some(token)))?;
        let movie = data["Items"]
            .as_array()
            .context("No library items")?
            .iter()
            .find(|m| {
                m["ImageTags"]["Logo"].is_string()
                    && m["ImageTags"]["Primary"].is_string()
                    && m["ProviderIds"]["Imdb"].is_string()
            })
            .context("No movie with logo and IMDb ID in sample")?;
        let id = movie["Id"].as_str().context("Missing ID")?;
        assert!(item_imdb(id).is_some());
        let plain = artwork(&client, token, id)?;
        let marked = marked_poster(&client, token, id, plain.clone());
        assert_eq!(marked.dimensions(), (96, 96));
        assert!(plain != marked, "No visible movie wordmark");
        Ok(())
    }

    #[test]
    #[ignore = "requires paired Jellyfin playing an episode with a transparent series logo"]
    fn live_series_artwork() -> Result<()> {
        let login = Command::new("secret-tool")
            .arg("lookup")
            .args(KEY)
            .output()?;
        let credentials: Value = serde_json::from_slice(&login.stdout)?;
        let token = credentials["token"].as_str().context("Missing login")?;
        let client = client()?;
        let sessions = read_json(request(&client, "/Sessions", false, Some(token)))?;
        let v =
            select(&sessions, credentials["user"].as_str().unwrap()).context("No active video")?;
        let Some(Poster::Series(id)) = v.poster else {
            anyhow::bail!("No series")
        };
        let plain = artwork(&client, token, &id)?;
        let marked = marked_poster(&client, token, &id, plain.clone());
        assert_eq!(marked.dimensions(), (96, 96));
        assert!(plain != marked, "No visible wordmark");
        Ok(())
    }

    #[test]
    fn renders_pairing_and_video_frames() -> Result<()> {
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf"))?;
        let mut v = select(&json!([episode()]), "me").unwrap();
        let playing = crate::infobar::video(&font, &v)?;
        v.status = Status::Paused;
        let paused = crate::infobar::video(&font, &v)?;
        assert_ne!(playing, paused);
        v.duration = 0;
        v.cover = Some(Arc::new(RgbImage::new(96, 96)));
        for data in [
            playing,
            paused,
            crate::infobar::video(&font, &v)?,
            crate::infobar::pairing(&font, "123456")?,
        ] {
            let frame = image::load_from_memory(&data)?;
            assert_eq!((frame.width(), frame.height()), (248, 58));
        }
        Ok(())
    }
}
