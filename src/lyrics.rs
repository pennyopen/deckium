// SPDX-License-Identifier: MPL-2.0
use crate::media::{Position, Track};
use ab_glyph::FontRef;
use imageproc::drawing::text_size;
use std::{collections::VecDeque, process::Command, sync::mpsc, thread, time::Instant};

#[derive(Clone, PartialEq, Eq)]
struct Query {
    title: String,
    artist: String,
    album: String,
    seconds: u64,
}

impl Query {
    fn new(t: &Track) -> Option<Self> {
        if t.title.is_empty() || t.artists.is_empty() || t.duration == 0 {
            return None;
        }
        Some(Self {
            title: t.title.clone(),
            artist: t.artists.clone(),
            album: t.album.clone(),
            seconds: t.duration,
        })
    }
}

type Lines = Vec<(u64, String)>;

fn timestamp(s: &str) -> Option<u64> {
    let (minutes, rest) = s.split_once(':')?;
    let (seconds, fraction) = rest.split_once('.').unwrap_or((rest, ""));
    let seconds = seconds.parse::<u64>().ok()?;
    if seconds >= 60 || fraction.len() > 3 || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let ms = format!("{fraction:0<3}").parse::<u64>().ok()?;
    minutes
        .parse::<u64>()
        .ok()?
        .checked_mul(60000)?
        .checked_add(seconds * 1000 + ms)
}

fn parse(lrc: &str) -> Lines {
    let mut lines = vec![];
    for line in lrc.lines() {
        let mut text = line.trim();
        let mut times = Vec::new();
        while let Some((tag, rest)) = text.strip_prefix('[').and_then(|s| s.split_once(']'))
            && let Some(ms) = timestamp(tag)
        {
            times.push(ms);
            text = rest.trim();
        }
        for ms in times.into_iter().take(32) {
            lines.push((ms, text.chars().take(512).collect::<String>()));
        }
    }
    lines.sort_by_key(|l| l.0);
    if lines.iter().all(|(_, text)| text.is_empty()) {
        lines.clear();
    }
    lines
}

#[derive(serde::Deserialize)]
struct Record {
    #[serde(rename = "syncedLyrics")]
    synced: Option<String>,
}

fn fetch(q: &Query) -> Option<Lines> {
    let mut curl = Command::new("curl");
    curl.args([
        "-q",
        "-fsS",
        "--max-time",
        "6",
        "--max-filesize",
        "524288",
        "-A",
        "Deckium/0.1 (Linux Stream Deck controller)",
        "-G",
        "https://lrclib.net/api/get",
        "--data-urlencode",
        &format!("track_name={}", q.title),
        "--data-urlencode",
        &format!("artist_name={}", q.artist),
        "--data-urlencode",
        &format!("duration={}", q.seconds),
    ]);
    if !q.album.is_empty() {
        curl.args(["--data-urlencode", &format!("album_name={}", q.album)]);
    }
    let response = curl.output().ok()?;
    if !response.status.success() {
        return None;
    }
    let record: Record = serde_json::from_slice(&response.stdout).ok()?;
    Some(record.synced.as_deref().map(parse).unwrap_or_default())
}

pub const MIN_SIZE: f32 = 19.;

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub top: String,
    pub bottom: String,
    pub preview: bool,
}

type Timeline = Vec<(u64, Page)>;

// Prefer a nearby phrase boundary, but never split a word unless it exceeds a row.
fn wrap(font: &FontRef, text: &str, width: u32) -> Vec<String> {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = clean.as_str();
    let mut rows = Vec::new();
    while !rest.is_empty() {
        let mut end = 0;
        let mut word = 0;
        let mut phrase = 0;
        for (index, c) in rest.char_indices() {
            if c == ' ' {
                word = index;
                if rest[..index].ends_with([',', '.', '!', '?', ':', ';', '—']) {
                    phrase = index;
                }
            }
            let candidate = index + c.len_utf8();
            if text_size(MIN_SIZE, font, &rest[..candidate]).0 > width && end > 0 {
                break;
            }
            end = candidate;
        }
        let split = if end == rest.len() || word == 0 {
            end
        } else if phrase > 0 && text_size(MIN_SIZE, font, &rest[..phrase]).0 >= width * 2 / 3 {
            phrase
        } else {
            word
        };
        rows.push(rest[..split].trim_end().to_owned());
        rest = rest[split..].trim_start();
    }
    // Balance the final pair so a single word doesn't get stranded on its own.
    if let [.., first, last] = rows.as_mut_slice() {
        let span = |s: &str| text_size(MIN_SIZE, font, s).0;
        while let Some((head, word)) = first.rsplit_once(' ') {
            if first.ends_with([',', '.', '!', '?', ':', ';', '—']) {
                break;
            }
            let candidate = format!("{word} {last}");
            if span(&candidate) >= span(first) || span(&candidate) > width {
                break;
            }
            *last = candidate;
            first.truncate(head.len());
        }
    }
    rows
}

fn timeline(font: &FontRef, lines: &[(u64, String)], duration_ms: u64) -> Timeline {
    let width = elgato_streamdeck::info::Kind::Neo
        .lcd_image_format()
        .unwrap()
        .size
        .0 as u32
        - 12;
    let mut pages = Vec::new();
    if let Some((start, text)) = lines.first()
        && *start > 0
    {
        pages.push((
            0,
            Page {
                top: String::new(),
                bottom: text.clone(),
                preview: true,
            },
        ));
    }
    for (i, (start, text)) in lines.iter().enumerate() {
        let next = lines.get(i + 1);
        let rows = wrap(font, text, width);
        if rows.len() <= 1 {
            pages.push((
                *start,
                Page {
                    top: rows.into_iter().next().unwrap_or_default(),
                    bottom: next.map(|(_, s)| s.clone()).unwrap_or_default(),
                    preview: true,
                },
            ));
            continue;
        }
        // LRC provides line times. Divide this interval by the amount of text
        // in each two-row page, using playback time so seeks work in both directions.
        let end = next.map(|(ms, _)| *ms).unwrap_or(duration_ms);
        let span = end.saturating_sub(*start);
        let weight = |rows: &[String]| rows.iter().map(|s| s.chars().count() as u64).sum::<u64>();
        let total = weight(&rows);
        // Reserve a little reading time for each page, especially a short final phrase.
        let count = rows.len().div_ceil(2) as u64;
        let base = (span / count).min(600);
        let remaining = span - base * count;
        let mut consumed = 0u64;
        for (index, pair) in rows.chunks(2).enumerate() {
            let proportional =
                (u128::from(remaining) * u128::from(consumed) / u128::from(total)) as u64;
            let at = start + base * index as u64 + proportional;
            pages.push((
                at,
                Page {
                    top: pair[0].clone(),
                    bottom: pair.get(1).cloned().unwrap_or_default(),
                    preview: false,
                },
            ));
            consumed += weight(pair);
        }
    }
    pages
}

pub struct Lyrics {
    requests: mpsc::Sender<Option<Query>>,
    results: mpsc::Receiver<(Query, Timeline)>,
    active: Option<Query>,
    pages: Timeline,
    loading: bool,
    clock: Option<Position>,
    paused_at: Option<Instant>,
}

impl Lyrics {
    pub fn start(font: FontRef<'static>) -> Self {
        let (requests, jobs) = mpsc::channel::<Option<Query>>();
        let (results, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut cache: VecDeque<(Query, Timeline)> = VecDeque::new();
            while let Ok(job) = jobs.recv() {
                let Some(query) = jobs.try_iter().last().unwrap_or(job) else {
                    continue;
                };
                let lines = if let Some((_, lines)) = cache.iter().find(|(q, _)| q == &query) {
                    lines.clone()
                } else {
                    let Some(lines) = fetch(&query) else {
                        // Finish the lookup without caching a network failure.
                        if results.send((query, Vec::new())).is_err() {
                            break;
                        }
                        continue;
                    };
                    let lines = timeline(&font, &lines, query.seconds * 1000);
                    cache.push_front((query.clone(), lines.clone()));
                    cache.truncate(32);
                    lines
                };
                if results.send((query, lines)).is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            results: rx,
            active: None,
            pages: Vec::new(),
            loading: false,
            clock: None,
            paused_at: None,
        }
    }

    pub fn select(&mut self, enabled: bool, track: Option<&Track>) {
        let query = track.filter(|_| enabled).and_then(Query::new);
        if self.active != query {
            self.pages.clear();
            self.active = query;
            self.loading = self.requests.send(self.active.clone()).is_ok() && self.active.is_some();
        }
    }

    pub fn sync_playback(&mut self, sample: Option<Position>, paused: bool, now: Instant) {
        if paused {
            // Keep the interpolated position between Sidra's whole-second samples.
            let frozen = self.paused_at.get_or_insert(now);
            if let Some(new) = sample
                && self.clock.is_none_or(|old| old.ms != new.ms)
            {
                self.clock = Some(new);
                *frozen = new.sampled;
            }
        } else if self.paused_at.take().is_some() {
            self.clock = sample;
        } else {
            self.sync(sample);
        }
    }

    pub fn sync(&mut self, sample: Option<Position>) {
        self.paused_at = None;
        // Sidra rounds Position to whole seconds. Don't rewind on repeated samples.
        if let (Some(old), Some(new)) = (self.clock, sample)
            && old.ms == new.ms
            && new.sampled.duration_since(old.sampled).as_millis() < 1500
        {
            return;
        }
        self.clock = sample;
    }

    pub fn display(&mut self, now: Instant) -> &Page {
        use std::sync::LazyLock;
        fn message(text: &str) -> Page {
            Page {
                top: text.into(),
                bottom: String::new(),
                preview: false,
            }
        }
        static LOADING: LazyLock<Page> = LazyLock::new(|| message("Loading lyrics…"));
        static UNAVAILABLE: LazyLock<Page> = LazyLock::new(|| message("No lyrics available"));
        static GAP: LazyLock<Page> = LazyLock::new(|| message("…"));
        self.receive();
        if self.loading {
            &LOADING
        } else if self.pages.is_empty() || self.clock.is_none() {
            &UNAVAILABLE
        } else {
            self.current(now).unwrap_or(&GAP)
        }
    }

    fn receive(&mut self) {
        for (query, lines) in self.results.try_iter() {
            if Some(&query) == self.active.as_ref() {
                self.loading = false;
                self.pages = lines;
            }
        }
    }

    fn current(&self, now: Instant) -> Option<&Page> {
        let clock = self.clock?;
        let ms = clock.ms
            + self
                .paused_at
                .unwrap_or(now)
                .duration_since(clock.sampled)
                .as_millis() as u64;
        let next = self.pages.partition_point(|(start, _)| *start <= ms);
        let page = &self.pages.get(next.checked_sub(1)?)?.1;
        (!page.top.is_empty() || !page.bottom.is_empty()).then_some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn font() -> FontRef<'static> {
        FontRef::try_from_slice(include_bytes!("../assets/font.ttf")).unwrap()
    }
    fn rows(page: &Page) -> (&str, &str) {
        (&page.top, &page.bottom)
    }

    #[test]
    fn turning_lyrics_off_clears_the_page_and_ignores_late_results() {
        let (requests, jobs) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let now = Instant::now();
        let mut lyrics = Lyrics {
            requests,
            results: rx,
            active: None,
            pages: vec![],
            loading: false,
            paused_at: None,
            clock: Some(Position {
                ms: 1000,
                sampled: now,
            }),
        };
        let mut track = Track {
            title: "Test".into(),
            artists: "Artist".into(),
            duration: 120,
            ..Default::default()
        };
        lyrics.select(false, Some(&track));
        assert!(jobs.try_recv().is_err());

        lyrics.select(true, Some(&track));
        let query = jobs.try_recv().unwrap().unwrap();
        assert_eq!(lyrics.display(now).top, "Loading lyrics…");
        results.send((query.clone(), vec![])).unwrap();
        assert_eq!(lyrics.display(now).top, "No lyrics available");
        let pages = timeline(&font(), &parse("[00:02]Example"), 120000);
        results.send((query.clone(), pages.clone())).unwrap();
        assert_eq!(lyrics.display(now).bottom, "Example");
        assert_eq!(lyrics.display(now + Duration::from_secs(2)).top, "Example");

        lyrics.select(false, Some(&track));
        assert!(jobs.try_recv().unwrap().is_none());
        assert!(lyrics.current(now).is_none());
        results.send((query, pages)).unwrap();
        lyrics.receive();
        assert!(lyrics.current(now).is_none());

        track.title = "Another track".into();
        lyrics.select(false, Some(&track));
        assert!(jobs.try_recv().is_err());
        lyrics.select(true, Some(&track));
        assert_eq!(jobs.try_recv().unwrap().unwrap().title, track.title);
    }

    #[test]
    #[ignore = "requires LRCLIB access"]
    fn live_lookup_and_render() {
        let q = Query {
            title: "The Scientist".into(),
            artist: "Coldplay".into(),
            album: "A Rush of Blood to the Head".into(),
            seconds: 309,
        };
        let lines = fetch(&q).expect("LRCLIB request failed");
        assert!(lines.len() > 1);
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../assets/font.ttf")).unwrap();
        let pages = timeline(&font, &lines, 309000);
        let wrapped = pages
            .iter()
            .find(|(_, p)| !p.preview)
            .expect("No wrapped lines");
        let data = crate::infobar::lyrics(&font, &wrapped.1, false).unwrap();
        let lcd = image::load_from_memory(&data).unwrap();
        assert_eq!((lcd.width(), lcd.height()), (248, 58));
    }

    #[test]
    fn short_lines_preview_and_medium_lines_wrap_at_punctuation() {
        let font = font();
        let lines =
            parse("[00:00]Short\n[00:02]A longer test phrase, with a second part\n[00:05]End");
        let pages = timeline(&font, &lines, 6000);
        assert_eq!(pages.len(), 3);
        assert!(pages[0].1.preview);
        assert_eq!(pages[0].1.bottom, lines[1].1);
        assert!(!pages[1].1.preview);
        assert_eq!(
            rows(&pages[1].1),
            ("A longer test phrase,", "with a second part")
        );
    }

    #[test]
    fn long_words_keep_every_character_and_fit() {
        let font = font();
        let word = "Ābols".repeat(25);
        let rows = wrap(&font, &word, 236);
        assert!(rows.len() > 2);
        assert_eq!(rows.concat(), word);
        assert!(rows.iter().all(|s| text_size(MIN_SIZE, &font, s).0 <= 236));
    }

    #[test]
    fn timed_pages_follow_position_and_end_at_next_line() {
        let font = font();
        let mut lyrics = Lyrics::start(font.clone());
        let text =
            "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
        let lines = vec![(1000, text.into()), (7000, "End".into())];
        lyrics.pages = timeline(&font, &lines, 9000);
        let pages = lyrics.pages.clone();
        assert_eq!(pages.len(), 4);
        let boundary = pages[2].0;
        assert!((1600..=6400).contains(&boundary));
        let words = pages[1..3]
            .iter()
            .flat_map(|(_, page)| [&page.top, &page.bottom])
            .flat_map(|s| s.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(words, text);
        let now = Instant::now();
        for (ms, index) in [
            (1000, 1),
            (boundary - 1, 1),
            (boundary, 2),
            (7000, 3),
            (1200, 1),
        ] {
            lyrics.sync(Some(Position { ms, sampled: now }));
            assert_eq!(lyrics.current(now), Some(&pages[index].1));
        }
        let final_line = timeline(&font, &lines[..1], 7000);
        assert_eq!(final_line, pages[..3]);
    }

    #[test]
    fn paused_lyrics_hold_until_seek_or_resume() {
        let font = font();
        let mut lyrics = Lyrics::start(font.clone());
        lyrics.pages = timeline(
            &font,
            &parse("[00:00]First\n[00:01.50]Second\n[00:03]Third"),
            5000,
        );
        let now = Instant::now();
        let later = now + Duration::from_secs(30);
        lyrics.sync_playback(
            Some(Position {
                ms: 1000,
                sampled: now,
            }),
            false,
            now,
        );
        lyrics.sync_playback(
            Some(Position {
                ms: 1000,
                sampled: now,
            }),
            true,
            now + Duration::from_millis(600),
        );
        lyrics.sync_playback(None, true, later);
        let page = lyrics.current(later).unwrap();
        assert_eq!(page.top, "Second");
        assert_ne!(
            crate::infobar::lyrics(&font, page, true).unwrap(),
            crate::infobar::lyrics(&font, page, false).unwrap()
        );
        lyrics.sync_playback(
            Some(Position {
                ms: 3000,
                sampled: later,
            }),
            true,
            later,
        );
        assert_eq!(lyrics.current(later).unwrap().top, "Third");
        lyrics.sync_playback(
            Some(Position {
                ms: 1000,
                sampled: later,
            }),
            false,
            later,
        );
        assert_eq!(
            lyrics
                .current(later + Duration::from_millis(600))
                .unwrap()
                .top,
            "Second"
        );
    }

    #[test]
    fn handles_seeks_repeated_tags_and_missing_position() {
        let font = font();
        let mut lyrics = Lyrics::start(font.clone());
        lyrics.pages = timeline(
            &font,
            &parse(
                "[ar:Test]\n[00:03.5][00:01.50]First\n[00:02.025]Second\n[00:04.00]\n[99:99]Invalid",
            ),
            5000,
        );
        let now = Instant::now();
        let sample = |ms| Some(Position { ms, sampled: now });
        assert_eq!(lyrics.current(now).map(rows), None);
        lyrics.sync(sample(1500));
        assert_eq!(lyrics.current(now).map(rows), Some(("First", "Second")));
        assert_eq!(
            lyrics.current(now + Duration::from_millis(525)).map(rows),
            Some(("Second", "First"))
        );
        lyrics.sync(sample(4000));
        assert_eq!(lyrics.display(now).top, "…");
        assert_eq!(lyrics.current(now).map(rows), None);
        lyrics.sync(sample(1000));
        assert_eq!(lyrics.current(now).map(rows), Some(("", "First")));
        lyrics.sync(None);
        assert_eq!(lyrics.current(now).map(rows), None);
    }
}
