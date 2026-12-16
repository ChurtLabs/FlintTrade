//! The News widget's figures.
//!
//! Demo has no news source, and the desk never makes up headlines, so in
//! Demo the widget shows its frame and filters over a plain empty state.
//! The shape of a story and the filters are here so a feed in Practice and
//! Live can fill the same widget later. Nothing here touches a network.

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{en_in, words::desk};
use serde::{Deserialize, Serialize};

use crate::instrument::Instrument;

/// What a story is about, for the topic filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    /// Every topic. The default.
    #[default]
    All,
    /// The market as a whole.
    Markets,
    /// One company.
    Stocks,
    /// Commodities.
    Commodities,
    /// Anything else.
    Other,
}

impl Topic {
    /// Every filter, as the widget's tabs list them.
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Markets,
        Self::Stocks,
        Self::Commodities,
        Self::Other,
    ];

    /// The tab's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::All => desk::ALL,
            Self::Markets => desk::NEWS_MARKETS,
            Self::Stocks => desk::STOCKS,
            Self::Commodities => desk::NEWS_COMMODITIES,
            Self::Other => desk::NEWS_OTHER,
        }
    }
}

/// One story, as a feed would give it. Demo has none.
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    /// When it was published, IST.
    pub at: IstDateTime,
    /// The headline, as the feed gives it.
    pub headline: String,
    /// Who published it.
    pub source: String,
    /// What it is about (never `All`).
    pub topic: Topic,
    /// The instruments it names.
    pub instruments: Vec<Instrument>,
}

/// Where the widget's stories come from.
pub trait Feed {
    /// The stories, newest first.
    fn stories(&self) -> &[Story];
}

/// Demo's news: none. Demo has no news source and the desk makes up none.
#[derive(Clone, Copy, Debug, Default)]
pub struct DemoNews;

impl Feed for DemoNews {
    fn stories(&self) -> &[Story] {
        &[]
    }
}

/// A story's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// When, as 24-hour IST.
    pub time: String,
    /// The headline.
    pub headline: String,
    /// Who published it.
    pub source: String,
    /// The topic's name.
    pub topic: &'static str,
}

/// What the widget shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewsView {
    /// The stories that pass the filters, newest first.
    Stories(Vec<Row>),
    /// Nothing to show: a heading and why.
    Empty {
        /// The heading.
        title: &'static str,
        /// Why.
        detail: &'static str,
    },
}

/// The filters a News widget keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filters {
    /// The topic tab.
    #[serde(default)]
    pub topic: Topic,
    /// Only stories that name the linked instrument.
    #[serde(default)]
    pub linked_only: bool,
}

/// What `feed` shows through `filters`, with `linked` the instrument on the
/// widget's link colour, if any. A Demo feed always shows the empty state.
#[must_use]
pub fn build(feed: &dyn Feed, filters: Filters, linked: Option<Instrument>) -> NewsView {
    let stories = feed.stories();
    if stories.is_empty() {
        return NewsView::Empty {
            title: desk::NO_NEWS,
            detail: desk::NO_NEWS_DETAIL,
        };
    }
    let rows: Vec<Row> = stories
        .iter()
        .filter(|s| filters.topic == Topic::All || s.topic == filters.topic)
        .filter(|s| !filters.linked_only || linked.is_some_and(|l| s.instruments.contains(&l)))
        .map(|s| Row {
            time: en_in::time_hm(s.at.time()),
            headline: s.headline.clone(),
            source: s.source.clone(),
            topic: s.topic.name(),
        })
        .collect();
    if rows.is_empty() {
        NewsView::Empty {
            title: desk::NO_NEWS_MATCH,
            detail: desk::NO_NEWS_MATCH_DETAIL,
        }
    } else {
        NewsView::Stories(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    /// A feed for the tests, with neutral placeholder text: no headline is
    /// written to read like news.
    struct Fixed(Vec<Story>);

    impl Feed for Fixed {
        fn stories(&self) -> &[Story] {
            &self.0
        }
    }

    fn story(minute: u8, topic: Topic, instruments: Vec<Instrument>) -> Story {
        let date = Date::from_calendar_date(2026, Month::December, 15).expect("date");
        Story {
            at: IstDateTime::new(date, Time::from_hms(11, minute, 0).expect("time")),
            headline: format!("Placeholder {minute}"),
            source: "Test".to_owned(),
            topic,
            instruments,
        }
    }

    #[test]
    fn demo_shows_the_empty_state_and_no_headlines() {
        assert!(DemoNews.stories().is_empty());
        for topic in Topic::ALL {
            for linked_only in [false, true] {
                let view = build(
                    &DemoNews,
                    Filters { topic, linked_only },
                    Some(Instrument::Future),
                );
                assert_eq!(
                    view,
                    NewsView::Empty {
                        title: desk::NO_NEWS,
                        detail: desk::NO_NEWS_DETAIL,
                    }
                );
            }
        }
        assert!(desk::NO_NEWS_DETAIL.contains("Practice and Live"));
    }

    #[test]
    fn a_feed_fills_the_same_widget_through_the_filters() {
        let feed = Fixed(vec![
            story(40, Topic::Stocks, vec![Instrument::Stock { index: 1 }]),
            story(30, Topic::Markets, vec![Instrument::Future]),
            story(20, Topic::Commodities, Vec::new()),
        ]);
        let NewsView::Stories(all) = build(&feed, Filters::default(), None) else {
            panic!("stories");
        };
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].time, "11:40");
        assert_eq!(all[0].topic, desk::STOCKS);
        let markets = Filters {
            topic: Topic::Markets,
            linked_only: false,
        };
        let NewsView::Stories(only) = build(&feed, markets, None) else {
            panic!("stories");
        };
        assert_eq!(only.len(), 1);
        assert_eq!(only[0].headline, "Placeholder 30");
        let linked = Filters {
            topic: Topic::All,
            linked_only: true,
        };
        let NewsView::Stories(named) = build(&feed, linked, Some(Instrument::Future)) else {
            panic!("stories");
        };
        assert_eq!(named.len(), 1);
        // Nothing linked, or nothing that passes: the no-match state.
        let none = build(&feed, linked, None);
        assert_eq!(
            none,
            NewsView::Empty {
                title: desk::NO_NEWS_MATCH,
                detail: desk::NO_NEWS_MATCH_DETAIL,
            }
        );
    }

    #[test]
    fn the_filters_save_and_old_state_loads() {
        let filters = Filters {
            topic: Topic::Commodities,
            linked_only: true,
        };
        let value = serde_json::to_value(filters).expect("json");
        assert_eq!(
            value,
            serde_json::json!({"topic": "commodities", "linked_only": true})
        );
        let empty: Filters = serde_json::from_value(serde_json::json!({})).expect("filters");
        assert_eq!(empty, Filters::default());
        let names: Vec<&str> = Topic::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names, ["All", "Markets", "Stocks", "Commodities", "Other"]);
    }
}
