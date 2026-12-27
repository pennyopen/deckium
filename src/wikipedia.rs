// SPDX-License-Identifier: MPL-2.0
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use std::{process::Command, thread};

#[derive(Debug, PartialEq)]
pub enum Target {
    Artist(u64),
    Album(Option<u64>),
    Jellyfin(String),
}

fn article(target: Target) -> Option<String> {
    let (property, id) = match target {
        Target::Artist(id) => ("P2850", id.to_string()),
        Target::Album(id) => ("P2281", id?.to_string()),
        Target::Jellyfin(id) => ("P345", crate::jellyfin::item_imdb(&id)?),
    };
    lookup(property, &id)
}

fn lookup(property: &str, id: &str) -> Option<String> {
    let query = format!(
        r#"SELECT ?article WHERE {{ ?item wdt:{property} "{id}" . ?article schema:about ?item ; schema:isPartOf <https://en.wikipedia.org/> . }} LIMIT 1"#
    );
    let response = Command::new("curl")
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "5",
            "--max-filesize",
            "65536",
            "-A",
            "Deckium/0.1 (Linux Stream Deck controller)",
            "-G",
            "https://query.wikidata.org/sparql",
            "--data-urlencode",
            "format=json",
            "--data-urlencode",
            &format!("query={query}"),
        ])
        .output()
        .ok()?;
    if !response.status.success() {
        return None;
    }
    let data: serde_json::Value = serde_json::from_slice(&response.stdout).ok()?;
    let url = data
        .pointer("/results/bindings/0/article/value")?
        .as_str()?;
    url.starts_with("https://en.wikipedia.org/wiki/")
        .then(|| url.to_owned())
}

fn search(name: &str) -> String {
    format!(
        "https://en.wikipedia.org/wiki/Special:Search?search={}",
        utf8_percent_encode(name, NON_ALPHANUMERIC)
    )
}

pub fn open(target: Target, name: String) {
    thread::spawn(move || {
        let url = article(target).unwrap_or_else(|| search(&name));
        let focus = crate::kwin::Script::focus_browser();
        if let Err(error) = crate::action::launch("xdg-open", &[url]) {
            eprintln!("Opening Wikipedia failed: {error:#}");
            return;
        }
        match focus {
            Ok(guard) => {
                thread::sleep(std::time::Duration::from_secs(8));
                drop(guard);
            }
            Err(error) => eprintln!("Browser focus unavailable: {error:#}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_encodes_the_whole_name() {
        assert_eq!(
            search("A & B?"),
            "https://en.wikipedia.org/wiki/Special:Search?search=A%20%26%20B%3F"
        );
    }

    #[test]
    #[ignore = "requires Wikidata access"]
    fn live_movie_article() {
        assert_eq!(
            lookup("P345", "tt0133093").as_deref(),
            Some("https://en.wikipedia.org/wiki/The_Matrix")
        );
    }

    #[test]
    #[ignore = "requires Wikidata access"]
    fn live_series_article() {
        assert_eq!(
            lookup("P345", "tt0903747").as_deref(),
            Some("https://en.wikipedia.org/wiki/Breaking_Bad")
        );
    }

    #[test]
    #[ignore = "requires Wikidata access"]
    fn live_album_article() {
        assert_eq!(
            article(Target::Album(Some(269572838))).as_deref(),
            Some("https://en.wikipedia.org/wiki/Thriller_(album)")
        );
    }

    #[test]
    #[ignore = "requires Wikidata access"]
    fn live_artist_article() {
        assert_eq!(
            article(Target::Artist(412778295)).as_deref(),
            Some("https://en.wikipedia.org/wiki/Ariana_Grande")
        );
    }
}
