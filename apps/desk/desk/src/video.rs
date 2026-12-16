//! The video widget's saved list, kept in `desk-videos.json` beside the
//! layout file, and the reading of a pasted video link.
//!
//! The desk has no web view and makes no network calls, so it plays
//! nothing: it keeps the videos the user pastes and opens one in the
//! system's web browser. A link is read the way the widget's design
//! reference reads one: the bare 11-character video ID, a `watch?v=` link,
//! a `youtu.be` short link, or an `embed`, `shorts`, `live`, `v` or `e`
//! link, with an optional start time (`t=` or `start=`, in seconds or as
//! `1h2m3s`). Only YouTube's own hosts are taken, over `http` or `https`,
//! and the link opened is always one the desk builds from the ID and the
//! start, never the text that was pasted.

use std::path::{Path, PathBuf};

use flinttrade_view::words::desk;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::logbook;
use crate::settings::{read_json, write_json};

/// The videos file's name, in the layout file's folder.
pub const VIDEO_FILE: &str = "desk-videos.json";
/// The videos file's format.
pub const VIDEO_VERSION: u32 = 1;
/// The most videos the list keeps.
pub const MAX_VIDEOS: usize = 20;
/// The latest start the desk keeps, in seconds: a day.
const MAX_START: u32 = 86_400;

/// One saved video: its ID and where it starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    /// The 11-character video ID.
    pub code: String,
    /// Where it starts, in seconds.
    #[serde(default)]
    pub start: u32,
}

impl Video {
    /// The link the desk opens in the browser.
    #[must_use]
    pub fn url(&self) -> String {
        if self.start > 0 {
            format!(
                "https://www.youtube.com/watch?v={}&t={}s",
                self.code, self.start
            )
        } else {
            format!("https://www.youtube.com/watch?v={}", self.code)
        }
    }

    /// The video in one line: its ID and, when it does not start at the
    /// beginning, `from 1:20`.
    #[must_use]
    pub fn line(&self) -> String {
        if self.start == 0 {
            return self.code.clone();
        }
        let (h, m, s) = (self.start / 3600, self.start / 60 % 60, self.start % 60);
        let at = if h > 0 {
            format!("{h}:{m:02}:{s:02}")
        } else {
            format!("{m}:{s:02}")
        };
        format!("{} \u{00B7} {} {at}", self.code, desk::VIDEO_FROM)
    }
}

/// Whether `text` is a video ID: 11 letters, digits, `-` or `_`.
#[must_use]
pub fn is_code(text: &str) -> bool {
    text.len() == 11
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A start time in seconds: `90`, `90s` or `1h2m3s`. `None` when it is
/// none of these.
#[must_use]
pub fn seconds(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse::<u32>().ok().map(|s| s.min(MAX_START));
    }
    let mut total: u64 = 0;
    let mut number = String::new();
    let mut last_unit = 0u8;
    for c in text.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let (rank, scale) = match c {
            'h' => (1, 3600),
            'm' => (2, 60),
            's' => (3, 1),
            _ => return None,
        };
        // Each unit once, in order, each with a number.
        if number.is_empty() || rank <= last_unit || number.len() > 6 {
            return None;
        }
        total += number.parse::<u64>().ok()? * scale;
        number.clear();
        last_unit = rank;
    }
    if !number.is_empty() {
        return None;
    }
    Some(u32::try_from(total.min(u64::from(MAX_START))).unwrap_or(MAX_START))
}

/// The value of `key` in a `a=1&b=2` query.
fn query_value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

/// The video in `typed`, a pasted link or ID. `None` when it is not one
/// this widget reads.
#[must_use]
pub fn read_link(typed: &str) -> Option<Video> {
    let text = typed.trim();
    if is_code(text) {
        return Some(Video {
            code: text.to_owned(),
            start: 0,
        });
    }
    if text.chars().any(char::is_whitespace) {
        return None;
    }
    // The scheme, if any, must be the web's.
    let rest = match text.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.to_ascii_lowercase();
            if scheme != "https" && scheme != "http" {
                return None;
            }
            rest
        }
        None => text,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return None;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|p| host.strip_prefix(p))
        .unwrap_or(&host);
    let short = host == "youtu.be";
    if !short && host != "youtube.com" && host != "youtube-nocookie.com" {
        return None;
    }
    let (before_fragment, fragment) = tail.split_once('#').unwrap_or((tail, ""));
    let (path, query) = before_fragment
        .split_once('?')
        .unwrap_or((before_fragment, ""));
    let start = query_value(query, "t")
        .or_else(|| query_value(query, "start"))
        .or_else(|| query_value(fragment, "t"))
        .and_then(seconds)
        .unwrap_or(0);
    let steps: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let code = (if short {
        steps
            .first()
            .copied()
            .filter(|s| steps.len() == 1 && is_code(s))
    } else if let Some(v) = query_value(query, "v").filter(|v| is_code(v)) {
        Some(v)
    } else {
        steps.windows(2).find_map(|w| {
            (["embed", "shorts", "live", "v", "e"].contains(&w[0]) && is_code(w[1])).then_some(w[1])
        })
    })?;
    Some(Video {
        code: code.to_owned(),
        start,
    })
}

/// Why a pasted video was not added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddRefused {
    /// Nothing was pasted.
    Empty,
    /// It is not a video link or ID.
    NotALink,
    /// The video is on the list already.
    AlreadySaved,
    /// The list is full.
    Full,
}

impl AddRefused {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Empty => desk::VIDEO_NOTHING_PASTED,
            Self::NotALink => desk::VIDEO_NOT_A_LINK,
            Self::AlreadySaved => desk::VIDEO_ALREADY_SAVED,
            Self::Full => desk::VIDEO_LIST_FULL,
        }
    }
}

/// The saved videos, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Videos {
    /// The file's format.
    pub version: u32,
    /// The videos.
    pub videos: Vec<Video>,
}

impl Videos {
    /// The videos in `value`, leniently: an entry that is not a video is
    /// dropped, and so is a repeat.
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        let mut videos: Vec<Video> = Vec::new();
        for entry in value
            .get("videos")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Ok(mut video) = serde_json::from_value::<Video>(entry.clone()) else {
                continue;
            };
            video.start = video.start.min(MAX_START);
            if is_code(&video.code) && !videos.contains(&video) && videos.len() < MAX_VIDEOS {
                videos.push(video);
            }
        }
        Self {
            version: VIDEO_VERSION,
            videos,
        }
    }

    /// Adds the video in `typed` at the top of the list.
    ///
    /// # Errors
    ///
    /// Why it was not added; the list is unchanged.
    pub fn add(&mut self, typed: &str) -> Result<Video, AddRefused> {
        if typed.trim().is_empty() {
            return Err(AddRefused::Empty);
        }
        let video = read_link(typed).ok_or(AddRefused::NotALink)?;
        if self.videos.contains(&video) {
            return Err(AddRefused::AlreadySaved);
        }
        if self.videos.len() >= MAX_VIDEOS {
            return Err(AddRefused::Full);
        }
        self.version = VIDEO_VERSION;
        self.videos.insert(0, video.clone());
        Ok(video)
    }

    /// Takes the video at `index` off the list. Returns whether it was there.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.videos.len() {
            self.videos.remove(index);
            true
        } else {
            false
        }
    }
}

/// The videos file that goes with the layout file `layout`.
#[must_use]
pub fn video_path(layout: &Path) -> PathBuf {
    layout.with_file_name(VIDEO_FILE)
}

/// The saved videos, or none.
#[must_use]
pub fn read_videos(layout: &Path) -> Videos {
    read_json::<Value>(&video_path(layout)).map_or_else(
        || Videos {
            version: VIDEO_VERSION,
            videos: Vec::new(),
        },
        |v| Videos::from_value(&v),
    )
}

/// The saved videos, as a GPUI model every video widget observes. Every
/// change is written to the file at once.
pub struct VideoStore {
    /// The videos.
    pub list: Videos,
    path: PathBuf,
}

impl VideoStore {
    /// The store for the layout file `layout`, read from its videos file.
    #[must_use]
    pub fn new(layout: &Path) -> Self {
        Self {
            list: read_videos(layout),
            path: video_path(layout),
        }
    }

    /// Applies `change`; when it says something changed, saves the file and
    /// tells every widget watching.
    pub fn change<R>(
        &mut self,
        change: impl FnOnce(&mut Videos) -> R,
        changed: impl Fn(&R) -> bool,
        cx: &mut Context<'_, Self>,
    ) -> R {
        let result = change(&mut self.list);
        if changed(&result) {
            if let Err(e) = write_json(&self.path, &self.list) {
                logbook::note(&format!(
                    "videos: could not save {}: {e}",
                    self.path.display()
                ));
            }
            cx.notify();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "dQw4w9WgXcQ";

    fn read(text: &str) -> Option<(String, u32)> {
        read_link(text).map(|v| (v.code, v.start))
    }

    fn at(start: u32) -> Option<(String, u32)> {
        Some((ID.to_owned(), start))
    }

    #[::core::prelude::v1::test]
    fn links_are_read_as_the_reference_reads_them() {
        assert_eq!(read(ID), at(0));
        assert_eq!(read(&format!("  {ID}  ")), at(0));
        assert_eq!(
            read(&format!("https://www.youtube.com/watch?v={ID}")),
            at(0)
        );
        assert_eq!(
            read(&format!("youtube.com/watch?feature=share&v={ID}")),
            at(0)
        );
        assert_eq!(
            read(&format!("HTTP://M.YouTube.com/watch?v={ID}&t=90")),
            at(90)
        );
        assert_eq!(read(&format!("https://youtu.be/{ID}?t=1m20s")), at(80));
        assert_eq!(
            read(&format!("https://youtu.be/{ID}?si=abc&t=1h2m3s")),
            at(3723)
        );
        for kind in ["embed", "shorts", "live", "v", "e"] {
            assert_eq!(
                read(&format!("https://www.youtube.com/{kind}/{ID}")),
                at(0),
                "{kind}"
            );
        }
        assert_eq!(
            read(&format!(
                "https://www.youtube-nocookie.com/embed/{ID}?start=42"
            )),
            at(42)
        );
        assert_eq!(
            read(&format!("https://music.youtube.com/watch?v={ID}#t=30s")),
            at(30)
        );
        assert_eq!(
            read(&format!("https://www.youtube.com:443/watch?v={ID}")),
            at(0)
        );
        // A bad start time is ignored, not a reason to refuse the video.
        assert_eq!(read(&format!("https://youtu.be/{ID}?t=soon")), at(0));
    }

    #[::core::prelude::v1::test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "   ",
            "dQw4w9WgXc",
            "dQw4w9WgXcQQ",
            "dQw4w9WgX!Q",
            "https://www.youtube.com/",
            "https://www.youtube.com/watch?v=short",
            "https://vimeo.com/123456789",
            "https://example.com/watch?v=dQw4w9WgXcQ",
            "https://youtube.com.example.com/watch?v=dQw4w9WgXcQ",
            "https://notyoutube.com/watch?v=dQw4w9WgXcQ",
            "https://user@youtube.com/watch?v=dQw4w9WgXcQ",
            "javascript://youtube.com/watch?v=dQw4w9WgXcQ",
            "file:///home/me/dQw4w9WgXcQ",
            "ftp://youtube.com/watch?v=dQw4w9WgXcQ",
            "https://youtu.be/dQw4w9WgXcQ/extra",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ and more",
            "https://www.youtube.com/channel/dQw4w9WgXcQ",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[::core::prelude::v1::test]
    fn start_times_are_read_in_seconds() {
        assert_eq!(seconds("90"), Some(90));
        assert_eq!(seconds("90s"), Some(90));
        assert_eq!(seconds("2m"), Some(120));
        assert_eq!(seconds("1h"), Some(3600));
        assert_eq!(seconds("1h2m3s"), Some(3723));
        assert_eq!(seconds("999999999"), Some(86_400));
        for bad in ["", "s", "1x", "2s1m", "1m1m", "1h2", "-5", "1.5"] {
            assert_eq!(seconds(bad), None, "{bad}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_desk_opens_a_link_it_builds() {
        let video = read_link(&format!("https://youtu.be/{ID}?t=80&list=x#frag")).expect("video");
        assert_eq!(
            video.url(),
            format!("https://www.youtube.com/watch?v={ID}&t=80s")
        );
        assert_eq!(video.line(), format!("{ID} \u{00B7} from 1:20"));
        let plain = read_link(ID).expect("video");
        assert_eq!(plain.url(), format!("https://www.youtube.com/watch?v={ID}"));
        assert_eq!(plain.line(), ID);
        let long = Video {
            code: ID.to_owned(),
            start: 3723,
        };
        assert_eq!(long.line(), format!("{ID} \u{00B7} from 1:02:03"));
    }

    #[::core::prelude::v1::test]
    fn the_list_is_kept_within_its_limits() {
        let mut v = Videos::default();
        assert_eq!(v.add(" "), Err(AddRefused::Empty));
        assert_eq!(v.add("not a video"), Err(AddRefused::NotALink));
        assert!(v.add(ID).is_ok());
        assert_eq!(
            v.add(&format!("https://youtu.be/{ID}")),
            Err(AddRefused::AlreadySaved)
        );
        // The same video from another start is another entry, newest first.
        assert!(v.add(&format!("https://youtu.be/{ID}?t=10")).is_ok());
        assert_eq!(v.videos[0].start, 10);
        for i in 0..18 {
            assert!(v.add(&format!("abcdefghi{i:02}")).is_ok());
        }
        assert_eq!(v.videos.len(), MAX_VIDEOS);
        assert_eq!(v.add("zzzzzzzzzzz"), Err(AddRefused::Full));
        assert!(v.remove(0));
        assert!(!v.remove(99));
        assert_eq!(v.videos.len(), MAX_VIDEOS - 1);
        assert!(AddRefused::Full.words().contains("20"));
    }

    #[::core::prelude::v1::test]
    fn the_file_is_read_leniently_and_survives_a_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("flinttrade-desk-videos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = dir.join("desk-layout.json");
        // No file: an empty list.
        assert!(read_videos(&layout).videos.is_empty());
        let mut v = Videos::default();
        v.add(ID).expect("added");
        v.add(&format!("https://youtu.be/{ID}?t=5")).expect("added");
        write_json(&video_path(&layout), &v).expect("written");
        let back = read_videos(&layout);
        assert_eq!(back.videos, v.videos);
        assert_eq!(back.version, VIDEO_VERSION);
        // Damaged entries are dropped and the rest kept.
        let damaged = json!({
            "version": 1,
            "videos": [
                { "code": ID },
                { "code": "bad" },
                { "code": ID },
                { "start": 4 },
                "text",
                { "code": "abcdefghijk", "start": 99_999_999 }
            ]
        });
        let read = Videos::from_value(&damaged);
        assert_eq!(read.videos.len(), 2);
        assert_eq!(read.videos[0].start, 0);
        assert_eq!(read.videos[1].start, 86_400);
        assert!(Videos::from_value(&json!("nonsense")).videos.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
