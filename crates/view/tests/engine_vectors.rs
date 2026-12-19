//! Replays the engine answers recorded from the real Flask handlers by
//! `scripts/record_view_vectors/engine_routes.py`: every answer reads into
//! its type and writes back as the same JSON, and the System view model
//! words each one.

use std::path::PathBuf;

use flinttrade_view::engine::{
    ActionLogPage, Alive, Answer, AuditDay, AuthStatus, Condition, Health, Latency, Refusal,
    SignedIn,
};
use flinttrade_view::system::{self, Tone};
use flinttrade_view::words::system as w;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// One recorded answer: the HTTP status and the JSON body.
struct Recorded {
    status: u16,
    body: Value,
}

fn recorded(name: &str) -> Recorded {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "vectors",
        "engine",
        &format!("{name}.json"),
    ]
    .iter()
    .collect();
    let text = std::fs::read_to_string(&path).expect("vector file");
    let value: Value = serde_json::from_str(&text).expect("vector JSON");
    let status = value["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .expect("status");
    Recorded {
        status,
        body: value["body"].clone(),
    }
}

/// Reads the body as `T` and checks it writes back as the same JSON.
fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> (u16, T) {
    let answer = recorded(name);
    let value: T = serde_json::from_value(answer.body.clone())
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let back = serde_json::to_value(&value).expect("serialise");
    assert_eq!(back, answer.body, "{name} does not round-trip");
    (answer.status, value)
}

#[test]
fn every_recorded_answer_round_trips() {
    let (status, alive) = round_trip::<Alive>("alive");
    assert_eq!((status, alive.status.as_str()), (200, "ok"));

    let (status, fresh) = round_trip::<Answer<AuthStatus>>("auth_status_new");
    assert_eq!(status, 200);
    assert!(!fresh.data.is_setup);

    let (status, account) = round_trip::<Answer<AuthStatus>>("auth_status");
    assert_eq!(status, 200);
    let account = account.data;
    assert!(account.is_setup && account.has_pin && !account.is_locked);
    assert!(!account.totp_enabled);

    let (status, signed_in) = round_trip::<Answer<SignedIn>>("sign_in");
    assert_eq!(status, 200);
    assert_eq!(signed_in.data.username.as_deref(), Some("recorder"));
    assert_eq!(signed_in.data.mode, "practice");
    // The session never reaches a log line.
    let debug = format!("{:?}", signed_in.data);
    assert!(!debug.contains(&signed_in.data.token), "{debug}");

    for name in ["sign_in_refused", "not_signed_in", "session_ended"] {
        let (status, refusal) = round_trip::<Refusal>(name);
        assert_eq!(status, 401, "{name}");
        assert_eq!(refusal.status, "error");
    }

    let (status, signed_out) = round_trip::<Answer<Value>>("sign_out");
    assert_eq!(status, 200);
    assert_eq!(signed_out.status, "success");

    let (status, health) = round_trip::<Health>("health");
    assert_eq!(status, 503, "a degraded engine answers 503 with its health");
    assert_eq!(health.status, Condition::Degraded);

    let (status, unmeasured) = round_trip::<Health>("health_unmeasured");
    assert_eq!(status, 503);
    assert_eq!(unmeasured.status, Condition::Error);

    let (status, latency) = round_trip::<Answer<Latency>>("latency");
    assert_eq!(status, 200);
    assert_eq!(latency.data.len(), 2);
    let (_, empty) = round_trip::<Answer<Latency>>("latency_empty");
    assert!(empty.data.is_empty());

    let (status, log) = round_trip::<Answer<ActionLogPage>>("action_log");
    assert_eq!(status, 200);
    assert_eq!(log.data.entries.len(), 4);

    let (status, day) = round_trip::<Answer<AuditDay>>("audit_events");
    assert_eq!(status, 200);
    assert_eq!(day.data.total, 4);
    let (_, quiet) = round_trip::<Answer<AuditDay>>("audit_events_empty");
    assert!(quiet.data.logs.is_empty());
}

#[test]
fn health_reads_as_the_panel_lists_it() {
    let (_, health) = round_trip::<Health>("health");
    let view = system::health(&health);
    assert_eq!(view.overall.value, w::DEGRADED);
    assert_eq!(view.overall.tone, Tone::Warn);
    assert_eq!(view.read_at.as_deref(), Some("16 Dec 2026, 11:00:00 IST"));
    let lines: Vec<(&str, &str, Option<&str>, Tone)> = view
        .lines
        .iter()
        .map(|line| {
            (
                line.label,
                line.value.as_str(),
                line.detail.as_deref(),
                line.tone,
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            (
                w::BROKER_SESSIONS,
                "1 of 2 signed in",
                Some("Not signed in: kotak-family"),
                Tone::Warn
            ),
            (w::STORAGE, w::NOT_CHECKED, None, Tone::Plain),
            (w::DISK, "640.0 GB of 1,000.0 GB (64.0%)", None, Tone::Good),
            (w::MEMORY, "12.0 GB of 32.0 GB (37.5%)", None, Tone::Good),
            (w::ENGINE_MEMORY, "412 MB", None, Tone::Plain),
            (w::PROCESSOR, "23.4% · 16 cores", None, Tone::Good),
            (
                w::GRAPHICS_MEMORY,
                "6.0 GB of 16.0 GB (37.0%)",
                Some("NVIDIA RTX A4000"),
                Tone::Good
            ),
            (
                w::NETWORK,
                "Sent 1.15 GB · Received 9.20 GB",
                None,
                Tone::Plain
            ),
        ]
    );
}

#[test]
fn unmeasured_health_never_reads_as_zero() {
    let (_, health) = round_trip::<Health>("health_unmeasured");
    let view = system::health(&health);
    assert_eq!(view.overall.value, w::FAULT);
    assert_eq!(view.overall.tone, Tone::Bad);
    for line in &view.lines {
        assert!(!line.value.starts_with('0'), "{line:?}");
    }
    let disk = view
        .lines
        .iter()
        .find(|line| line.label == w::DISK)
        .expect("disk line");
    assert_eq!((disk.value.as_str(), disk.tone), (w::FAULT, Tone::Bad));
    for label in [w::MEMORY, w::PROCESSOR, w::GRAPHICS_MEMORY, w::NETWORK] {
        let line = view
            .lines
            .iter()
            .find(|line| line.label == label)
            .expect("line");
        assert_eq!(line.value, w::NOT_MEASURED, "{label}");
    }
}

#[test]
fn latency_reads_by_broker_with_the_slow_marks() {
    let (_, latency) = round_trip::<Answer<Latency>>("latency");
    let rows = system::latency(&latency.data);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].broker, "DHAN");
    assert_eq!(rows[0].orders, "5");
    assert_eq!(rows[0].average, "47.6 ms");
    assert_eq!(rows[0].p50, "44.7 ms");
    assert_eq!(rows[0].p99, "52.3 ms");
    assert_eq!(rows[0].tone, Tone::Plain);
    assert_eq!(rows[1].broker, "KOTAKNEO");
    assert_eq!(rows[1].p95, "80.1 ms");

    let mut slow = latency.data.clone();
    if let Some(stats) = slow.get_mut("DHAN") {
        stats.p99_ms = 250.0;
    }
    if let Some(stats) = slow.get_mut("KOTAKNEO") {
        stats.p99_ms = 750.0;
    }
    let rows = system::latency(&slow);
    assert_eq!(rows[0].tone, Tone::Warn);
    assert_eq!(rows[1].tone, Tone::Bad);
}

#[test]
fn the_action_log_reads_in_words_and_ist() {
    let (_, log) = round_trip::<Answer<ActionLogPage>>("action_log");
    let rows = system::actions(&log.data);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].time, "16 Dec 2026, 10:30:08 IST");
    assert_eq!(rows[0].action, "Broker session renewed");
    assert_eq!(rows[0].by, w::BY_ENGINE);
    assert_eq!(rows[0].details, "broker: dhan");
    assert_eq!(rows[1].action, "Kill switch on");
    assert_eq!(rows[1].tone, Tone::Bad);
    assert_eq!(rows[2].action, "Mode changed");
    assert_eq!(rows[2].details, "from: explore · to: practice");
    assert_eq!(rows[3].action, "Signed in");
    assert_eq!(rows[3].by, "recorder");
    assert_eq!(rows[3].time, "16 Dec 2026, 10:30:05 IST");
}

#[test]
fn the_order_audit_reads_in_words_and_rupees() {
    let (_, day) = round_trip::<Answer<AuditDay>>("audit_events");
    let rows = system::audit(&day.data);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].event, "Kill switch on");
    assert_eq!(rows[0].details, "Day loss limit");
    assert_eq!(rows[0].tone, Tone::Bad);
    assert_eq!(rows[0].time, "16 Dec 2026, 10:30:16 IST");
    assert_eq!(rows[1].event, "Safety check");
    assert_eq!(rows[1].tone, Tone::Bad);
    assert!(
        rows[1].details.starts_with("L3 refused · "),
        "{}",
        rows[1].details
    );
    assert!(rows[1].details.ends_with("Most open lots reached"));
    assert_eq!(rows[2].event, "Order placed");
    assert_eq!(rows[2].details, "BUY 75 NIFTY26DEC24000CE at ₹112.35");
    assert_eq!(rows[3].tone, Tone::Plain);
    assert!(rows[3].details.starts_with("L2 passed"));
}

#[test]
fn journal_answers_round_trip_and_score_as_the_terminal_did() {
    use flinttrade_core::journal::review::YearMonth;
    use flinttrade_view::engine::{DailyNote, JournalPage, route};
    use flinttrade_view::journal::{Journal, NoteState, Shade, SideFilter, note_view};
    use time::macros::date;

    let start = date!(2026 - 12 - 14);
    let end = date!(2026 - 12 - 16);
    assert_eq!(
        route::journal_fills(start, end, Some("Mean & revert")),
        "/api/v1/trades/journal?start_date=2026-12-14&end_date=2026-12-16&limit=1000\
         &strategy=Mean%20%26%20revert"
    );
    assert_eq!(route::journal_note(end), "/api/v1/journal/notes/2026-12-16");

    let (status, page) = round_trip::<Answer<JournalPage>>("journal_fills");
    assert_eq!(status, 200);
    let page = page.data;
    assert_eq!((page.trades.len(), page.total), (9, 9));
    let journal = Journal::new(&page, start, end);
    assert_eq!(journal.slice_note(), None);
    assert_eq!(journal.range_words(), "14 Dec 2026 to 16 Dec 2026");

    // The scores, as the terminal's Performance tab worked them out: the
    // restored fill counts in the P&L but not in the wins and losses.
    let p = journal.performance();
    let tile = |label: &str| {
        p.tiles
            .iter()
            .find(|t| t.label == label)
            .unwrap_or_else(|| panic!("{label}"))
            .clone()
    };
    let net = tile("Net P&L");
    assert_eq!(net.value, "+₹2,976.27");
    assert_eq!(net.tone, Tone::Good);
    assert_eq!(
        net.detail.as_deref(),
        Some("Gross +₹3,134.50, charges ₹158.23")
    );
    assert_eq!(
        tile("Closed fills").detail.as_deref(),
        Some("2 won, 2 lost")
    );
    assert_eq!(tile("Win rate").value, "50.0%");
    assert_eq!(tile("Profit factor").value, "2.78");
    assert_eq!(tile("Expectancy").value, "+₹578.63");
    assert_eq!(tile("Reward to risk").value, "2.78 : 1");
    assert_eq!(tile("Best fill").value, "+₹2,152.50");
    assert_eq!(tile("Worst fill").value, "-₹678.00");
    assert_eq!(tile("Largest drawdown").value, "₹1,296.75");
    assert_eq!(p.streaks[0].value, "1 win");
    assert_eq!(p.streaks[2].value, "2 losses");
    assert_eq!(
        p.equity.last().map(ToString::to_string).as_deref(),
        Some("3134.50")
    );
    assert_eq!(
        p.restored.as_deref(),
        Some("1 fill restored from a backup is left out of the scores.")
    );
    assert_eq!(
        p.strategies
            .iter()
            .map(|r| (r.name.as_str(), r.value.as_str()))
            .collect::<Vec<_>>(),
        [("manual", "+₹2,992.50"), ("Breakout", "-₹678.00")]
    );
    assert_eq!(p.weekdays[1].value, "+₹201.25");
    assert_eq!(p.months[0].name, "Dec 2026");

    let b = journal.breakdown();
    assert_eq!(b.tiles[0].value, "+₹626.90");
    assert_eq!(b.tiles[2].value, "3");
    assert!(b.holding.is_empty() || b.holding[0].detail.is_some());
    assert_eq!(b.weeks[0].name, "Week 51, 2026");
    assert_eq!(b.best_days[0].name, "16 Dec 2026");
    assert_eq!(b.worst_days[0].name, "15 Dec 2026");
    assert_eq!(b.reward_spread.iter().map(|(_, n)| n).sum::<usize>(), 3);

    // The calendar: three months ending with December, today ringed.
    let c = journal.calendar(YearMonth::of(end), end);
    assert_eq!(
        c.months
            .iter()
            .map(|m| m.title.as_str())
            .collect::<Vec<_>>(),
        ["Oct 2026", "Nov 2026", "Dec 2026"]
    );
    let december: Vec<_> = c.months[2].weeks.iter().flatten().flatten().collect();
    assert_eq!(december.len(), 31);
    let today = december.iter().find(|cell| cell.today).expect("today");
    assert_eq!(today.day, 16);
    assert_eq!(today.shade, Shade::Strong);
    assert_eq!(today.detail, "16 Dec 2026: +₹2,152.50 over 1 fill");
    assert!(december.iter().filter(|cell| cell.future).count() == 15);
    // 1 Dec 2026 is a Tuesday: the grid starts with one blank Monday.
    assert!(c.months[2].weeks[0][0].is_none());

    // The Fills tab: newest first, IST times, filters with counts.
    let list = journal.fill_list(SideFilter::Sell, "nifty");
    assert_eq!(list.filters[0].1, "All (8)");
    assert_eq!(list.rows.len(), 4);
    assert_eq!(list.rows[0].time, "16 Dec 2026, 10:26 IST");
    assert_eq!(list.rows[0].value, "₹18,03,082.50");
    assert_eq!(list.footer, "4 fills, realised +₹2,992.50, charges ₹126.83");
    assert!(list.csv.lines().nth(1).is_some_and(|line| line
        == "2026-12-16 10:26:40,NIFTY26DECFUT,NFO,Sell,75,24041.1,1803082.5,2152.5,55.75,manual"));

    // A cut range says so.
    let (_, capped) = round_trip::<Answer<JournalPage>>("journal_fills_capped");
    let capped = Journal::new(&capped.data, start, end);
    assert_eq!(
        capped.slice_note().as_deref(),
        Some("Showing the first 3 of 9 fills. Narrow the days to score them all.")
    );
    let (_, one) = round_trip::<Answer<JournalPage>>("journal_fills_strategy");
    assert!(
        one.data
            .trades
            .iter()
            .all(|t| t.strategy.as_deref() == Some("Breakout"))
    );
    let (_, none) = round_trip::<Answer<JournalPage>>("journal_fills_empty");
    assert!(Journal::new(&none.data, start, end).is_empty());

    // Notes: read, saved, cleared, and a day that does not exist refused.
    for name in ["journal_note_empty", "journal_note_cleared"] {
        let (status, note) = round_trip::<Answer<DailyNote>>(name);
        assert_eq!(status, 200);
        assert!(note.data.content.is_empty() && note.data.updated_at.is_none());
        let view = note_view(end, "", NoteState::Saved, Some(&note.data));
        assert_eq!(view.state, "No note yet");
    }
    for name in ["journal_note_saved", "journal_note"] {
        let (status, note) = round_trip::<Answer<DailyNote>>(name);
        assert_eq!(status, 200);
        let view = note_view(end, &note.data.content, NoteState::Saved, Some(&note.data));
        assert_eq!(view.state, "Saved at 10:31:00 IST");
        assert_eq!(view.words, "28 words");
    }
    let (status, refusal) = round_trip::<Refusal>("journal_note_bad_date");
    assert_eq!((status, refusal.status.as_str()), (400, "error"));
}

/// Reads the body as `T` and checks that what it writes back is part of the
/// recorded JSON, field for field: for answers with parts the client
/// deliberately does not read.
fn read_part_of<T: DeserializeOwned + Serialize>(name: &str) -> (u16, T) {
    fn within(back: &Value, recorded: &Value, at: &str) {
        match (back, recorded) {
            (Value::Object(back), Value::Object(recorded)) => {
                for (key, value) in back {
                    let Some(there) = recorded.get(key) else {
                        panic!("{at}.{key} is not in the recording");
                    };
                    within(value, there, &format!("{at}.{key}"));
                }
            }
            (Value::Array(back), Value::Array(recorded)) => {
                assert_eq!(back.len(), recorded.len(), "{at}");
                for (i, (b, r)) in back.iter().zip(recorded).enumerate() {
                    within(b, r, &format!("{at}[{i}]"));
                }
            }
            _ => assert_eq!(back, recorded, "{at}"),
        }
    }
    let answer = recorded(name);
    let value: T = serde_json::from_value(answer.body.clone())
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    within(
        &serde_json::to_value(&value).expect("serialise"),
        &answer.body,
        name,
    );
    (answer.status, value)
}

#[test]
fn broker_answers_round_trip_and_read_as_the_terminal_showed_them() {
    use flinttrade_view::brokers::Brokers;
    use flinttrade_view::engine::{
        AccountStatusPage, BrokerCatalogue, LoginKind, RateLimits, SdkStatus, SignInOutcome,
        VaultAccounts,
    };
    use flinttrade_view::words::brokers as b;

    // The catalogue: the six brokers, with no login field read.
    let (status, catalogue) = read_part_of::<Answer<BrokerCatalogue>>("broker_catalogue");
    assert_eq!(status, 200);
    let catalogue = catalogue.data;
    let names: Vec<&str> = catalogue
        .brokers
        .iter()
        .map(|b| b.display_name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Dhan",
            "Upstox",
            "Kotak Neo",
            "Groww",
            "INDmoney",
            "Delta Exchange"
        ]
    );
    let dhan = &catalogue.brokers[0];
    assert!(dhan.connectable && dhan.requires_static_ip);
    assert_eq!(dhan.auth_methods[0].kind, LoginKind::Oauth);
    assert_eq!(
        dhan.sdk_attestation.as_ref().map(|a| a.status),
        Some(SdkStatus::Ok)
    );
    let written = serde_json::to_string(&catalogue).expect("serialise");
    for unread in [
        "\"fields\"",
        "credential_defaults",
        "\"mcp\"",
        "redirect_uri",
    ] {
        assert!(!written.contains(unread), "{unread} was read");
    }

    let (status, accounts) = round_trip::<Answer<VaultAccounts>>("broker_accounts");
    assert_eq!(status, 200);
    let accounts = accounts.data;
    assert_eq!(accounts.accounts.len(), 5);
    assert_eq!(accounts.accounts[1].sign_in, Some(SignInOutcome::Rejected));
    let (status, refusal) = round_trip::<Refusal>("broker_accounts_no_vault");
    assert_eq!((status, refusal.status.as_str()), (503, "error"));

    let (status, page) = round_trip::<Answer<AccountStatusPage>>("account_status");
    assert_eq!(status, 200);
    let page = page.data;
    assert_eq!(
        (
            page.summary.total,
            page.summary.connected,
            page.summary.needs_reauth
        ),
        (5, 2, 1)
    );
    let (_, empty) = round_trip::<Answer<AccountStatusPage>>("account_status_empty");
    assert!(empty.data.accounts.is_empty());

    let (status, limits) = round_trip::<RateLimits>("rate_limits");
    assert_eq!(status, 200);
    assert_eq!(limits.limits.len(), 2);
    let (_, none) = round_trip::<RateLimits>("rate_limits_empty");
    assert!(none.limits.is_empty());

    // The merged list, worded.
    let view = Brokers {
        catalogue: Some(&catalogue),
        accounts: Some(&accounts),
        status: Some(&page),
        limits: Some(&limits),
    };
    let rows = view.account_rows();
    let seen: Vec<(&str, &str, &str, &str)> = rows
        .iter()
        .map(|r| (r.title.as_str(), r.broker.as_str(), r.id.as_str(), r.state))
        .collect();
    assert_eq!(
        seen,
        [
            ("Dhan main", "Dhan", "••••4821", b::CONNECTED_READ),
            ("Dhan", "Dhan", "••••6604", b::SIGN_IN_REJECTED),
            ("Kotak Neo", "Kotak Neo", "••••3307", b::CONNECTED_READ),
            ("Upstox swing", "Upstox", "••••5562", b::RETRY_LATER),
            ("Groww", "Groww", "••••1190", b::COMING_SOON),
        ]
    );
    assert_eq!(rows[0].tags, [b::PRIMARY]);
    assert_eq!(
        rows[0].detail.as_deref(),
        Some("Session until 17 Dec 2026, 08:00 IST")
    );
    assert_eq!(rows[0].tone, Tone::Good);
    assert_eq!(rows[1].tone, Tone::Bad);
    assert_eq!(
        rows[1].detail.as_deref(),
        Some("Dhan rejected the token. Connect again.")
    );
    assert_eq!(rows[1].next, Some(b::SIGN_IN_IN_TERMINAL));
    assert_eq!(rows[2].tags, [b::READ_ONLY]);
    assert!(
        rows[2]
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with(b::NEO_READ_ONLY))
    );
    assert_eq!(rows[3].tone, Tone::Warn);
    // No full account id reaches any word on the screen.
    for row in &rows {
        let shown = format!("{row:?}");
        for account in &accounts.accounts {
            assert!(
                !shown.contains(&account.account_id),
                "a row shows a full account id"
            );
        }
    }

    // From the status rows alone, the same states, and the id still masked
    // where the engine's row name held it.
    let alone = Brokers {
        catalogue: Some(&catalogue),
        status: Some(&page),
        ..Brokers::default()
    };
    let rows = alone.account_rows();
    assert_eq!(rows[1].title, "Dhan");
    assert_eq!(rows[1].state, b::NEEDS_FRESH_SIGN_IN);
    assert_eq!(rows[3].state, b::RETRY_LATER);
    assert_eq!(rows[4].state, b::COMING_SOON);
    for row in &rows {
        let shown = format!("{row:?}");
        assert!(!shown.contains("SAMPLE-"), "a row shows a full account id");
    }

    let tiles = view.tiles();
    let tiles: Vec<(&str, &str)> = tiles.iter().map(|t| (t.label, t.value.as_str())).collect();
    assert_eq!(
        tiles,
        [
            (b::ACCOUNTS, "5"),
            (b::SIGNED_IN, "2 of 5"),
            (b::NEED_SIGN_IN, "1"),
            (b::OPEN_BROKERS, "3 of 6"),
        ]
    );

    let brokers = view.broker_rows();
    assert_eq!(brokers.len(), 6);
    assert_eq!(brokers[0].state, b::SIGN_IN_OPEN);
    assert_eq!(brokers[0].sdk, "dhanhq 2.0.2, ready");
    assert_eq!(brokers[0].accounts, "2 accounts");
    assert!(brokers[0].methods[0].ends_with("(in the browser)"));
    assert_eq!(brokers[2].sdk, "kotakneoapi 2.0.0 wanted, 1.2.0 installed");
    assert_eq!(brokers[3].state, b::COMING_SOON);
    assert_eq!(brokers[3].sdk, "growwapi 1.5.0, not installed");
    assert!(!brokers[3].waiting_on.is_empty());
    assert_eq!(brokers[4].sdk, b::SDK_NOT_NEEDED);
    assert!(brokers[5].tags.is_empty(), "Delta needs no fixed address");

    let limits = view.limit_rows();
    let seen: Vec<(&str, &str, &str, Option<&str>)> = limits
        .iter()
        .map(|l| {
            (
                l.broker.as_str(),
                l.orders.as_str(),
                l.data.as_str(),
                l.quotes.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("Dhan", "10 a second", "3 a second", Some("1 a second")),
            ("Kotak Neo", "10 a second", b::NO_LIMIT, None),
        ]
    );

    // Nothing read, nothing shown: no account is made up.
    let nothing = Brokers::default();
    assert!(nothing.account_rows().is_empty());
    assert!(nothing.tiles().is_empty());
    assert!(nothing.broker_rows().is_empty());
    assert!(nothing.limit_rows().is_empty());
}

#[test]
fn data_answers_round_trip_and_read_as_the_terminal_showed_them() {
    use flinttrade_view::data::Data;
    use flinttrade_view::engine::{
        DatasetCatalogue, DatasetStatus, SourceKind, StoreSummary, TickStatus,
    };
    use flinttrade_view::words::data as d;

    // The tick recorder: off with no recorder, its counters with one, and
    // its faults by kind, with none of the engine's own words shown.
    let (status, off) = round_trip::<Answer<TickStatus>>("data_ticks_off");
    assert_eq!(status, 200);
    let off = off.data;
    assert!(!off.enabled && off.watchlist.is_empty());
    let view = Data {
        ticks: Some(&off),
        ..Data::default()
    };
    let capture = view.tick_capture().expect("read");
    assert_eq!(
        (capture.state, capture.tone),
        (d::TICKS_UNAVAILABLE, Tone::Plain)
    );
    assert_eq!(capture.detail, Some(d::TICKS_OFF_DETAIL));
    assert!(capture.counts.is_empty() && capture.faults.is_empty());

    let (_, kept) = round_trip::<Answer<TickStatus>>("data_ticks");
    let kept = kept.data;
    let view = Data {
        ticks: Some(&kept),
        ..Data::default()
    };
    let capture = view.tick_capture().expect("read");
    // The engine reports capture off whatever the recorder counted, as the
    // terminal showed it, with the counters beside it.
    assert_eq!(capture.state, d::TICKS_UNAVAILABLE);
    let counts: Vec<(&str, &str)> = capture
        .counts
        .iter()
        .map(|l| (l.label, l.value.as_str()))
        .collect();
    assert_eq!(
        counts,
        [
            (d::TICKS_WRITTEN, "1,47,900"),
            (d::TICKS_RECEIVED, "1,48,260"),
            (d::TICKS_WAITING, "340"),
            (d::TICKS_DROPPED, "20"),
            (d::TICKS_REFUSED, "15"),
        ]
    );
    assert_eq!(
        capture.symbols,
        [
            "NIFTY (NSE)",
            "BANKNIFTY (NSE)",
            "NIFTY26DECFUT (NFO)",
            "SENSEX26DECFUT (BFO)"
        ]
    );
    assert!(capture.faults.is_empty());
    assert_eq!(view.tiles()[0].value, "1,47,900");

    let (_, faulty) = round_trip::<Answer<TickStatus>>("data_ticks_errors");
    let faulty = faulty.data;
    let capture = Data {
        ticks: Some(&faulty),
        ..Data::default()
    }
    .tick_capture()
    .expect("read");
    assert_eq!(capture.faults, [d::FAULT_SETUP, d::FAULT_WRITE]);
    let shown = format!("{capture:?}");
    for engine_words in [
        "Disk write failed",
        "Feed source closed",
        "Native tick capture",
    ] {
        assert!(!shown.contains(engine_words), "{shown}");
    }

    // The local price store: empty, then three bar lengths, shortest first.
    let (status, empty) = round_trip::<Answer<StoreSummary>>("data_store_empty");
    assert_eq!(status, 200);
    let empty = empty.data;
    assert_eq!(empty.tables.len(), 5);
    let view = Data {
        store: Some(&empty),
        ..Data::default()
    };
    assert!(view.store_rows().is_empty());
    assert_eq!(view.tiles()[0].value, "0");

    let (_, store) = round_trip::<Answer<StoreSummary>>("data_store");
    let store = store.data;
    let view = Data {
        store: Some(&store),
        ..Data::default()
    };
    let rows: Vec<(String, String, String, String)> = view
        .store_rows()
        .into_iter()
        .map(|r| (r.bars, r.rows, r.symbols, r.span))
        .collect();
    let row = |bars: &str, rows: &str, symbols: &str, span: &str| {
        (
            bars.to_owned(),
            rows.to_owned(),
            symbols.to_owned(),
            span.to_owned(),
        )
    };
    assert_eq!(
        rows,
        [
            row(d::FIVE_MINUTES, "3", "1", "16 Dec 2026"),
            row(d::ONE_HOUR, "1", "1", "16 Dec 2026"),
            row(d::DAILY, "6", "2", "14 Dec 2026 to 16 Dec 2026"),
        ]
    );
    assert_eq!(view.tiles()[0].value, "10");

    // The datasets: the scope (the session's principal) is not read.
    let (status, native) = read_part_of::<Answer<DatasetCatalogue>>("data_datasets_native");
    assert_eq!(status, 200);
    let native = native.data;
    assert!(
        native
            .datasets
            .iter()
            .all(|d| d.source_kind == SourceKind::Native)
    );
    let view = Data {
        datasets: Some(&native),
        ..Data::default()
    };
    assert!(view.no_histories());
    let titles: Vec<String> = view.dataset_rows().into_iter().map(|r| r.title).collect();
    assert_eq!(
        titles,
        [d::NATIVE_QUOTES, d::NATIVE_HISTORY, d::NATIVE_TICKS]
    );

    let (_, catalogue) = read_part_of::<Answer<DatasetCatalogue>>("data_datasets");
    let catalogue = catalogue.data;
    let written = serde_json::to_string(&catalogue).expect("serialise");
    for unread in ["scope", "principal", "portfolio"] {
        assert!(!written.contains(unread), "{unread} was read");
    }
    assert_eq!(catalogue.datasets[0].status, DatasetStatus::Partial);
    let view = Data {
        datasets: Some(&catalogue),
        ..Data::default()
    };
    assert!(!view.no_histories());
    let rows = view.dataset_rows();
    let seen: Vec<(&str, &str, &str, Option<&str>)> = rows
        .iter()
        .map(|r| {
            (
                r.title.as_str(),
                r.detail.as_str(),
                r.state,
                r.coverage.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen[..2],
        [
            (
                "BANKNIFTY26DECFUT",
                "NFO · 1-minute bars",
                d::PARTIAL,
                Some("3 of 4 bars · 1 bar missing")
            ),
            (
                "NIFTY26DECFUT",
                "NFO · 1-minute bars",
                d::COMPLETE,
                Some("3 of 3 bars")
            ),
        ]
    );
    assert_eq!(rows[2].state, d::UNAVAILABLE);
    assert_eq!(rows[2].detail, d::NATIVE_DETAIL);
    assert_eq!(view.tiles()[0].value, "2");

    // The stores and disk, as System words them.
    let (_, health) = round_trip::<Health>("health");
    let storage = Data {
        health: Some(&health),
        ..Data::default()
    }
    .storage();
    let labels: Vec<&str> = storage.iter().map(|l| l.label).collect();
    assert_eq!(labels, [w::STORAGE, w::DISK]);
}

#[test]
fn automation_answers_round_trip_and_read_as_the_terminal_showed_them() {
    use flinttrade_view::automation::{self, Automation};
    use flinttrade_view::engine::{
        JobList, JobStatus, Lifecycle, ProcessState, RunnerList, ScanAlertList, ScanLevel,
        StrategyList, StrategyLog,
    };
    use flinttrade_view::words::automation as a;

    // Refusals: no runner, no scan alert store, a strategy the runner does
    // not hold.
    for (name, status) in [
        ("automation_strategies_off", 503),
        ("automation_scan_alerts_off", 503),
        ("automation_strategy_log_gone", 404),
    ] {
        let (got, refusal) = round_trip::<Refusal>(name);
        assert_eq!((got, refusal.status.as_str()), (status, "error"), "{name}");
    }

    // Uploaded strategies: the process id and log path are not read.
    let (status, stopped) = read_part_of::<Answer<StrategyList>>("automation_strategies");
    assert_eq!(status, 200);
    let stopped = stopped.data;
    let written = serde_json::to_string(&stopped).expect("serialise");
    for unread in ["log_path", "pid"] {
        assert!(!written.contains(unread), "{unread} was read");
    }
    assert!(
        stopped
            .strategies
            .iter()
            .all(|s| s.state == ProcessState::Stopped)
    );
    let view = Automation {
        strategies: Some(&stopped),
        ..Automation::default()
    };
    let rows = view.strategy_rows();
    assert_eq!(
        rows.iter()
            .map(|r| (r.name.as_str(), r.state))
            .collect::<Vec<_>>(),
        [
            ("nifty_breakout", a::STOPPED),
            ("bank_mean_revert", a::STOPPED)
        ]
    );
    assert!(
        rows.iter()
            .all(|r| r.detail.is_none() && r.figures.is_none())
    );
    assert_eq!(
        view.summary(),
        [(a::STRATEGIES, "0 of 2 running".to_owned())]
    );

    let (_, states) = read_part_of::<Answer<StrategyList>>("automation_strategies_states");
    let states = states.data;
    let view = Automation {
        strategies: Some(&states),
        ..Automation::default()
    };
    let rows = view.strategy_rows();
    let seen: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.name.as_str(),
                r.state,
                r.tone,
                r.detail.as_deref(),
                r.figures.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("nifty_breakout", a::STOPPED, Tone::Plain, None, None),
            (
                "bank_mean_revert",
                a::UNREADABLE_PROCESS,
                Tone::Warn,
                Some(a::REASON_TREE_UNREADABLE),
                None
            ),
            (
                "nifty_orb",
                a::RUNNING,
                Tone::Good,
                None,
                Some("212.4 MB · Up 1 h 2 min")
            ),
            (
                "gap_fade",
                a::CRASHED,
                Tone::Bad,
                Some("It ended with code 1."),
                None
            ),
        ]
    );
    let tiles = view.tiles();
    let tiles: Vec<(&str, &str, Tone)> = tiles
        .iter()
        .map(|t| (t.label, t.value.as_str(), t.tone))
        .collect();
    assert_eq!(
        tiles,
        [
            (a::TILE_RUNNING, "1", Tone::Plain),
            (a::TILE_CRASHED, "1", Tone::Bad)
        ]
    );

    // A strategy's log, split as the terminal split it.
    let (status, log) = round_trip::<Answer<StrategyLog>>("automation_strategy_log");
    assert_eq!(status, 200);
    let lines = automation::log_lines(&log.data);
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0].time.as_deref(), Some("2026-12-16 10:20:01"));
    assert_eq!(
        lines.iter().map(|l| l.level).collect::<Vec<_>>(),
        [
            Some(a::LEVEL_INFO),
            Some(a::LEVEL_INFO),
            Some(a::LEVEL_WARNING),
            Some(a::LEVEL_ERROR),
            None
        ]
    );
    assert_eq!(lines[3].tone, Tone::Bad);
    assert_eq!(lines[4].message, "a line with no time or level");
    let (_, empty) = round_trip::<Answer<StrategyLog>>("automation_strategy_log_empty");
    assert!(automation::log_lines(&empty.data).is_empty());

    // The in-process runners.
    let (_, none) = round_trip::<Answer<RunnerList>>("automation_monitors_none");
    assert!(none.data.strategies.is_empty());
    let (status, runners) = round_trip::<Answer<RunnerList>>("automation_monitors");
    assert_eq!(status, 200);
    let runners = runners.data;
    assert_eq!(runners.strategies[2].state, Lifecycle::Error);
    let view = Automation {
        runners: Some(&runners),
        ..Automation::default()
    };
    let rows: Vec<(String, String, &str, Tone, String, bool)> = view
        .runner_rows()
        .into_iter()
        .map(|r| {
            (
                r.name,
                r.exchange,
                r.state,
                r.tone,
                r.ticks,
                r.warning.is_some(),
            )
        })
        .collect();
    let row = |name: &str, exchange: &str, state, tone, ticks: &str, warned| {
        (
            name.to_owned(),
            exchange.to_owned(),
            state,
            tone,
            ticks.to_owned(),
            warned,
        )
    };
    assert_eq!(
        rows,
        [
            row(
                "nifty_orb",
                "NSE",
                a::ACTIVE,
                Tone::Good,
                "18,430 ticks",
                false
            ),
            row(
                "banknifty_straddle",
                "NFO",
                a::PAUSED,
                Tone::Warn,
                "6,120 ticks",
                false
            ),
            row(
                "finnifty_trend",
                "NFO",
                a::FAULT,
                Tone::Bad,
                "940 ticks",
                true
            ),
        ]
    );

    // Scheduled jobs: housekeeping hidden until asked for, times in IST.
    let (_, none) = round_trip::<Answer<JobList>>("automation_jobs_none");
    assert!(none.data.jobs.is_empty());
    let (status, jobs) = round_trip::<Answer<JobList>>("automation_jobs");
    assert_eq!(status, 200);
    let jobs = jobs.data;
    assert_eq!(jobs.jobs[0].status, JobStatus::Paused);
    let view = Automation {
        jobs: Some(&jobs),
        ..Automation::default()
    };
    assert_eq!(view.system_jobs(), 3);
    let shown: Vec<_> = view
        .job_rows(false)
        .into_iter()
        .map(|r| (r.name, r.schedule, r.state, r.last_run, r.runs, r.failures))
        .collect();
    let job = |name: &str, schedule, state, last: &str, runs: &str| {
        (
            name.to_owned(),
            schedule,
            state,
            last.to_owned(),
            runs.to_owned(),
            None::<String>,
        )
    };
    assert_eq!(
        shown,
        [
            job(
                "Square-off warning",
                a::AT_SET_TIMES,
                a::PAUSED,
                a::NEVER_RUN,
                "0 runs"
            ),
            job(
                "Post-market analysis",
                a::AT_SET_TIMES,
                a::JOB_ON,
                "16 Dec 2026, 10:30:55 IST",
                "2 runs"
            ),
            job(
                "Scan alerts",
                a::AT_INTERVAL,
                a::JOB_ON,
                "16 Dec 2026, 10:31:05 IST",
                "3 runs"
            ),
            job(
                "Weekly review",
                a::AT_SET_TIMES,
                a::JOB_OFF,
                a::NEVER_RUN,
                "0 runs"
            ),
        ]
    );
    let all = view.job_rows(true);
    assert_eq!(all.len(), 7);
    let failed = all
        .iter()
        .find(|r| r.name == "Tick data clean-up")
        .expect("tick clean-up");
    assert_eq!(failed.failures.as_deref(), Some("1 failure"));
    assert_eq!(view.tiles()[0].value, "5");

    // Scan alerts.
    let (_, empty) = round_trip::<Answer<ScanAlertList>>("automation_scan_alerts_empty");
    assert!(empty.data.alerts.is_empty());
    let (status, alerts) = round_trip::<Answer<ScanAlertList>>("automation_scan_alerts");
    assert_eq!(status, 200);
    let alerts = alerts.data;
    assert_eq!(
        alerts.alerts[2].conditions[0].value,
        ScanLevel::Range([40.0, 60.0])
    );
    let view = Automation {
        alerts: Some(&alerts),
        ..Automation::default()
    };
    let rows = view.alert_rows();
    assert_eq!(rows[0].name, "RSI strong");
    assert_eq!((rows[0].state, rows[0].tone), (a::ON, Tone::Good));
    assert_eq!(rows[0].scope, "Nifty 50 · NSE · Daily bars");
    assert_eq!(rows[0].conditions, ["RSI (period 14) above 70"]);
    assert_eq!(
        rows[0].cadence,
        "Every 15 minutes · Quiet for 60 minutes after a match"
    );
    assert_eq!(rows[0].last_run, "16 Dec 2026, 10:16:00 IST");
    assert_eq!(rows[1].scope, "Nifty Bank · NSE · 15-minute bars");
    assert_eq!(
        rows[1].conditions,
        ["Volume spike (period 20) above 2.5", "RSI crosses above 55"]
    );
    assert_eq!(rows[2].scope, "TCS, HDFCBANK, SBIN · BSE · Daily bars");
    assert_eq!(rows[2].conditions, ["RSI between 40 and 60"]);
    assert_eq!(
        (rows[2].state, rows[2].last_run.as_str()),
        (a::OFF, a::NOT_RUN_YET)
    );
    assert_eq!(view.summary(), [(a::SCAN_ALERTS, "2 of 3 on".to_owned())]);

    // A page of the order audit, as System words it.
    let (status, page) = round_trip::<Answer<AuditDay>>("automation_audit_page");
    assert_eq!(status, 200);
    let page = page.data;
    let rows = automation::audit(&page);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        automation::audit_shown(rows.len() + 2, page.total),
        "Showing 4 of 4"
    );
}

#[test]
fn practice_answers_round_trip_and_read_as_the_desk_shows_them() {
    use flinttrade_core::Decimal;
    use flinttrade_core::codes::Mode;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_view::engine::{
        AccountStatusPage, OperatorStatus, PracticeFundsAnswer, PracticeOrders, PracticePositions,
    };
    use flinttrade_view::practice::{self, Blocked, ModeReading};
    use std::str::FromStr;

    let now = IstDateTime::from_unix_millis(1_797_310_800_000).expect("time");

    // The broker sessions, as the engine's account status counts them.
    let (_, brokers) = round_trip::<Answer<AccountStatusPage>>("account_status");
    let brokers = brokers.data.summary;
    assert!(brokers.connected > 0);
    let (_, no_brokers) = round_trip::<Answer<AccountStatusPage>>("account_status_empty");
    let no_brokers = no_brokers.data.summary;

    // The session's mode, as the order routes read it.
    let (status, signed_in) = read_part_of::<Answer<OperatorStatus>>("operator_status");
    assert_eq!(status, 200);
    let reading = ModeReading::of(&signed_in.data, Some(&brokers), now);
    assert_eq!(reading.claim, Some(Mode::Practice));
    assert_eq!(reading.live_unlocked, Some(false));
    assert_eq!(reading.engine_kill_switch, Some(false));
    assert_eq!(practice::check(true, Some(&reading), now), Ok(()));
    // Practice needs a connected broker as well.
    let alone = ModeReading::of(&signed_in.data, Some(&no_brokers), now);
    assert_eq!(
        practice::check(true, Some(&alone), now),
        Err(Blocked::NoBroker)
    );

    let (_, live) = read_part_of::<Answer<OperatorStatus>>("operator_status_live");
    let live = ModeReading::of(&live.data, Some(&brokers), now);
    assert_eq!(
        practice::check(true, Some(&live), now),
        Err(Blocked::NotPractice(Mode::Live))
    );
    // The old engine's example claim is just an unknown claim now.
    let (_, example) = read_part_of::<Answer<OperatorStatus>>("operator_status_explore");
    let example = ModeReading::of(&example.data, Some(&brokers), now);
    assert_eq!(example.claim, None);
    assert_eq!(
        practice::check(true, Some(&example), now),
        Err(Blocked::Unknown)
    );
    let (status, refused) = round_trip::<Refusal>("operator_status_signed_out");
    assert_eq!((status, refused.status.as_str()), (401, "error"));

    // An empty Practice account.
    let (status, funds) = round_trip::<Answer<PracticeFundsAnswer>>("practice_funds_empty");
    assert_eq!(status, 200);
    let (_, positions) = read_part_of::<Answer<PracticePositions>>("practice_positions_empty");
    let (_, orders) = round_trip::<Answer<PracticeOrders>>("practice_orders_empty");
    assert!(practice::position_rows(&positions.data).is_empty());
    assert!(practice::order_rows(&orders.data).is_empty());
    assert_eq!(
        practice::mtm(&funds.data.funds, &positions.data),
        Decimal::ZERO
    );

    // A put held and a call bought and sold.
    let (_, funds) = round_trip::<Answer<PracticeFundsAnswer>>("practice_funds");
    // Each amount is read exactly on arrival, through the float's shortest
    // text, so the float's last digits are kept and none is added.
    assert_eq!(
        funds.data.funds.realized_pnl.to_string(),
        "1458.7500000000014"
    );
    assert_eq!(funds.data.funds.estimated_charges.to_string(), "26.09");
    let (_, positions) = read_part_of::<Answer<PracticePositions>>("practice_positions");
    let rows = practice::position_rows(&positions.data);
    assert_eq!(rows.len(), 1);
    let put = &rows[0];
    assert_eq!(
        (
            put.symbol.as_str(),
            put.product.as_str(),
            put.net.as_str(),
            put.average.as_str(),
            put.realised.as_str(),
            put.open.as_str(),
            put.tone,
            put.note
        ),
        (
            "NIFTY29DEC2623900PE",
            "NRML",
            "75",
            "₹98.40",
            "0.00",
            "-618.75",
            Tone::Bad,
            None
        )
    );
    // Booked ₹1,458.75 on the call, less ₹618.75 open on the put.
    assert_eq!(
        practice::mtm(&funds.data.funds, &positions.data),
        Decimal::from_str("840.00").expect("decimal")
    );
    let figures: Vec<(&str, String)> = practice::figures(&funds.data.funds, &positions.data)
        .into_iter()
        .map(|f| (f.label, f.value))
        .collect();
    assert_eq!(
        figures,
        [
            ("Available", "₹9,94,078.75".to_owned()),
            ("Used margin", "₹7,380.00".to_owned()),
            ("Realised P&L", "+1,458.75".to_owned()),
            ("Open P&L", "-618.75".to_owned()),
            ("Practice MTM", "+840.00".to_owned()),
        ]
    );
    let kill = practice::engine_kill_switch(Some(&reading));
    assert_eq!((kill.value.as_str(), kill.tone), ("Off", Tone::Good));
    assert_eq!(practice::engine_kill_switch(None).value, "Unknown");

    let (_, orders) = read_part_of::<Answer<PracticeOrders>>("practice_orders");
    type OrderLine = (
        String,
        String,
        String,
        String,
        String,
        &'static str,
        Option<String>,
    );
    let rows: Vec<OrderLine> = practice::order_rows(&orders.data)
        .into_iter()
        .map(|r| {
            (
                r.time,
                r.symbol,
                r.side,
                r.quantity,
                r.price,
                r.status,
                r.filled_at,
            )
        })
        .collect();
    let row = |time: &str, symbol: &str, side: &str, price: &str, filled: &str| {
        (
            time.to_owned(),
            symbol.to_owned(),
            side.to_owned(),
            "75".to_owned(),
            price.to_owned(),
            "Complete",
            Some(filled.to_owned()),
        )
    };
    assert_eq!(
        rows,
        [
            row(
                "10:42:00",
                "NIFTY29DEC2624000CE",
                "SELL",
                "₹131.80",
                "₹131.80"
            ),
            row(
                "10:41:00",
                "NIFTY29DEC2624000CE",
                "BUY",
                "₹112.35",
                "₹112.35"
            ),
            row("10:40:00", "NIFTY29DEC2623900PE", "BUY", "₹98.40", "₹98.40"),
        ]
    );
}

#[test]
fn evaluation_answers_read_as_the_desk_shows_them() {
    use flinttrade_view::engine::{Adoption, Experiment, Ping, Trial, route};
    use flinttrade_view::evaluation::{self, TrialKind};
    use flinttrade_view::words::evaluation as e;

    let words = |lines: &[system::Line]| -> Vec<(&'static str, String, Tone)> {
        lines
            .iter()
            .map(|l| (l.label, l.value.clone(), l.tone))
            .collect()
    };
    let says = |label: &'static str, value: &str, tone: Tone| (label, value.to_owned(), tone);

    // The decision model before it is started: both down, no record.
    let (status, ping) = read_part_of::<Ping>("evaluation_ping");
    assert_eq!(status, 200);
    let lines = evaluation::decision_model(&ping);
    assert_eq!(
        words(&lines),
        [
            says(e::PRACTICE_MODEL, "Not running", Tone::Plain),
            says(e::LIVE_MODEL, "Not running", Tone::Plain),
            says(e::LIVE_QUALIFICATION, "None", Tone::Plain),
            says(e::WHY_NOT_READY, "Not started", Tone::Warn),
            says(e::READ_AT, "16 Dec 2026, 10:30:01 IST", Tone::Plain),
        ]
    );
    assert_eq!(lines[2].detail.as_deref(), Some(e::LIVE_LOCKED));

    // Practice ready, Live not.
    let (_, ping) = read_part_of::<Ping>("evaluation_ping_practice");
    let lines = words(&evaluation::decision_model(&ping));
    assert_eq!(lines[0], says(e::PRACTICE_MODEL, "Ready", Tone::Good));
    assert_eq!(lines[1], says(e::LIVE_MODEL, "Not running", Tone::Plain));
    assert_eq!(lines[2], says(e::LIVE_QUALIFICATION, "None", Tone::Plain));
    assert!(lines.iter().all(|l| l.0 != e::WHY_NOT_READY));

    // Both ready, with a Live qualification record.
    let (_, ping) = read_part_of::<Ping>("evaluation_ping_qualified");
    let lines = words(&evaluation::decision_model(&ping));
    assert_eq!(lines[1], says(e::LIVE_MODEL, "Ready", Tone::Good));
    assert_eq!(
        lines[2],
        says(e::LIVE_QUALIFICATION, "On record", Tone::Plain)
    );

    // A model run, by its id.
    assert_eq!(
        route::experiment(&"e".repeat(32)),
        format!("/api/v1/backtest/experiments/{}", "e".repeat(32))
    );
    assert_eq!(route::adoption("a b"), "/api/v1/backtest/adoptions/a%20b");
    let (status, run) = read_part_of::<Answer<Experiment>>("evaluation_experiment");
    assert_eq!(status, 200);
    let run = run.data;
    assert_eq!(
        words(&evaluation::run_lines(&run)),
        [
            says(e::MODEL, "nifty-signal-v3", Tone::Plain),
            says(e::ROLE, "Signal", Tone::Plain),
            says(e::MADE_BY, "Training", Tone::Plain),
            says(e::STRATEGY, "NIFTY 5m signal", Tone::Plain),
            says(
                e::DATA,
                "Recorded history, provenance qualified",
                Tone::Plain
            ),
            says(e::GRADER, "independent-forward-v1", Tone::Plain),
            says(e::TRAINING_JOB, "train-nifty-signal-3", Tone::Plain),
            says(e::TRIALS, "3 trials", Tone::Plain),
        ]
    );
    assert_eq!(evaluation::trials_to_read(&run), run.trials.as_slice());

    // Its three trials side by side: a backtest, a graded forward test on
    // the held-out window, and one with no result yet.
    let trials: Vec<Trial> = ["backtest", "forward", "unfinished"]
        .iter()
        .map(|name| {
            let (status, trial) =
                read_part_of::<Answer<Trial>>(&format!("evaluation_trial_{name}"));
            assert_eq!(status, 200);
            trial.data
        })
        .collect();
    let ids: Vec<&str> = trials.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        ids,
        run.trials.iter().map(String::as_str).collect::<Vec<_>>()
    );
    let table = evaluation::side_by_side(&trials);
    let kinds: Vec<TrialKind> = table.columns.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [
            TrialKind::Backtest,
            TrialKind::ForwardTest,
            TrialKind::Unfinished
        ]
    );
    assert_eq!(TrialKind::ForwardTest.heading(), e::FORWARD_TEST);
    let rows: Vec<(String, Vec<String>)> = table
        .rows
        .iter()
        .map(|r| {
            (
                r.label.clone(),
                r.cells.iter().map(|c| c.text.clone()).collect(),
            )
        })
        .collect();
    let row = |label: &str, cells: [&str; 3]| {
        (
            label.to_owned(),
            cells.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>(),
        )
    };
    let none = e::NO_FIGURE;
    assert_eq!(
        rows,
        [
            row(e::STATE, ["Completed", "Completed", "No result yet"]),
            row(e::QUALIFIES, ["No", "Yes", none]),
            row("Total return", ["12.40%", none, none]),
            row("CAGR", ["11.80%", none, none]),
            row("Sharpe ratio", ["1.42", "1.08", none]),
            row("Sortino ratio", ["1.97", none, none]),
            row("Max drawdown", ["-6.30%", "-7.10%", none]),
            row("Win rate", ["54.20%", none, none]),
            row("Profit factor", ["1.38", none, none]),
            row("Trades", ["118", none, none]),
            row("Expectancy per trade", ["₹412.50", none, none]),
            row(e::SUITE, [none, "forward-suite-dec-2026", none]),
            row(e::RECEIPT, [none, "forward-receipt-1", none]),
            row(
                e::REASON,
                [none, none, "No terminal evidence; do not replay"]
            ),
        ]
    );
    assert_eq!(table.rows[0].cells[0].tone, Tone::Good);
    assert_eq!(table.rows[1].cells[1].tone, Tone::Good);
    assert_eq!(table.rows[6].cells[1].tone, Tone::Warn);

    // An id the engine does not hold, and a run outside the session's
    // data scope.
    let (status, refusal) = round_trip::<Refusal>("evaluation_experiment_unknown");
    assert_eq!(
        (status, refusal.code.as_deref()),
        (400, Some("invalid_model_control"))
    );
    let (status, refusal) = round_trip::<Refusal>("evaluation_experiment_refused");
    assert_eq!(
        (status, refusal.code.as_deref()),
        (403, Some("evaluation_scope_not_owned"))
    );

    // A completed adoption for Practice, with its qualification evidence.
    let (status, adoption) = read_part_of::<Answer<Adoption>>("evaluation_adoption");
    assert_eq!(status, 200);
    let adoption = adoption.data;
    assert_eq!(
        evaluation::adopted_for_practice(&adoption),
        Some("nifty-signal-v3")
    );
    assert_eq!(
        words(&evaluation::adoption_lines(&adoption)),
        [
            says(e::CANDIDATE, "nifty-signal-v3", Tone::Plain),
            says(e::KIND, "Adopt", Tone::Plain),
            says(e::RUN, "practice-signal (Signal)", Tone::Plain),
            says(e::OUTCOME, "Adopted", Tone::Good),
            says(e::STEP, "Verified", Tone::Plain),
            says(
                e::BEFORE,
                "nifty-signal-v2 in Practice, generation 4",
                Tone::Plain
            ),
            says(
                e::AFTER,
                "nifty-signal-v3 in Practice, generation 5",
                Tone::Plain
            ),
        ]
    );
    assert_eq!(
        words(&evaluation::qualification_lines(&adoption)),
        [
            says(e::MODEL, "nifty-signal-v3", Tone::Plain),
            says(e::ROLE, "Signal", Tone::Plain),
            says(e::QUALIFIES, "Yes", Tone::Good),
            says(e::INDEPENDENT, "Yes", Tone::Plain),
            says(e::POLICY, "forward-v1", Tone::Plain),
            says(e::RECEIPT, "forward-receipt-1", Tone::Plain),
            says(e::VALID_UNTIL, "15 Jan 2027, 10:30:00 IST", Tone::Plain),
        ]
    );

    // A refused adoption: nothing bound, no evidence attached.
    let (_, refused) = read_part_of::<Answer<Adoption>>("evaluation_adoption_refused");
    let refused = refused.data;
    assert_eq!(evaluation::adopted_for_practice(&refused), None);
    assert!(evaluation::qualification_lines(&refused).is_empty());
    let lines = words(&evaluation::adoption_lines(&refused));
    assert_eq!(lines[0], says(e::CANDIDATE, "nifty-signal-v4", Tone::Plain));
    assert_eq!(lines[3], says(e::OUTCOME, "Refused", Tone::Bad));
    assert_eq!(
        lines[4],
        says(
            e::REASON,
            "Exact independent, prospective and role-specific qualification required",
            Tone::Plain
        )
    );

    // Unknown, and no adoption owner.
    let (status, unknown) = round_trip::<Refusal>("evaluation_adoption_unknown");
    assert_eq!((status, unknown.status.as_str()), (404, "error"));
    let (status, off) = round_trip::<Refusal>("evaluation_adoption_off");
    assert_eq!((status, off.status.as_str()), (503, "unavailable"));
}

#[test]
fn evaluation_lists_read_as_the_desk_shows_them() {
    use flinttrade_view::engine::{
        AdoptionPage, ExperimentPage, LiveQualification, ModelFilePage, RetrainingPage, route,
    };
    use flinttrade_view::evaluation::{self, Row};
    use flinttrade_view::words::evaluation as e;

    let says = |row: &Row| -> (String, Vec<String>, String, Tone) {
        (
            row.title.clone(),
            row.details.clone(),
            row.status.clone(),
            row.tone,
        )
    };
    let row = |title: &str, details: &[&str], status: &str, tone: Tone| {
        (
            title.to_owned(),
            details.iter().map(|d| (*d).to_owned()).collect::<Vec<_>>(),
            status.to_owned(),
            tone,
        )
    };
    let lines = |lines: &[system::Line]| -> Vec<(&'static str, String, Tone)> {
        lines
            .iter()
            .map(|l| (l.label, l.value.clone(), l.tone))
            .collect()
    };
    let line = |label: &'static str, value: &str, tone: Tone| (label, value.to_owned(), tone);

    assert_eq!(
        route::page(route::EXPERIMENTS, route::EVALUATION_PAGE, 40),
        "/api/v1/backtest/experiments?limit=20&offset=40"
    );

    // Model runs, newest first, one a page: a backtest of a plain strategy,
    // then the trained signal model with its three trials.
    let (status, first) = round_trip::<Answer<ExperimentPage>>("evaluation_experiments");
    assert_eq!(status, 200);
    let first = first.data;
    assert_eq!((first.total, first.limit, first.offset), (2, 1, 0));
    let rows: Vec<Row> = first.experiments.iter().map(evaluation::run_row).collect();
    assert_eq!(rows[0].id, "f".repeat(32));
    assert_eq!(
        says(&rows[0]),
        row(
            "Opening range breakout (Trading)",
            &[
                "Backtest, NIFTY on NSE, 5m bars",
                "2 Nov 2026 to 27 Nov 2026, ₹2,50,000.00 to start",
                "Recorded history, provenance qualified, 1 trial",
            ],
            "Newest trial: Completed",
            Tone::Good,
        )
    );
    let next = evaluation::next_offset(first.offset, first.experiments.len(), first.total);
    assert_eq!(next, Some(1));
    let (_, more) = round_trip::<Answer<ExperimentPage>>("evaluation_experiments_more");
    let more = more.data;
    assert_eq!(more.offset, 1);
    assert_eq!(
        evaluation::next_offset(more.offset, more.experiments.len(), more.total),
        None
    );
    let mut shown = rows;
    evaluation::append_new(
        &mut shown,
        more.experiments.iter().map(evaluation::run_row).collect(),
    );
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1].id, "e".repeat(32), "the run the id lookup reads");
    assert_eq!(
        says(&shown[1]),
        row(
            "nifty-signal-v3 (Signal)",
            &[
                "Training, NIFTY 5m signal, 5m bars",
                "₹10,00,000.00 to start",
                "Recorded history, provenance qualified, 3 trials",
            ],
            "Newest trial: No result yet",
            Tone::Plain,
        )
    );
    let (status, refused) = round_trip::<Refusal>("evaluation_experiments_refused");
    assert_eq!(
        (status, refused.code.as_deref()),
        (403, Some("operator_session_required"))
    );
    let (status, bad) = round_trip::<Refusal>("evaluation_experiments_bad_limit");
    assert_eq!(
        (status, bad.message.as_deref()),
        (400, Some("limit must be an integer"))
    );

    // Adoptions, newest first: the refused one, then the one bound for
    // Practice.
    let (status, adoptions) = round_trip::<Answer<AdoptionPage>>("evaluation_adoptions");
    assert_eq!(status, 200);
    let adoptions = adoptions.data;
    let rows: Vec<_> = adoptions
        .adoptions
        .iter()
        .map(|a| says(&evaluation::adoption_row(a)))
        .collect();
    assert_eq!(
        rows,
        [
            row(
                "nifty-signal-v4 for practice-signal (Signal)",
                &[
                    "Adopt, expected generation 5",
                    "Exact independent, prospective and role-specific qualification required",
                ],
                "Refused",
                Tone::Bad,
            ),
            row(
                "nifty-signal-v3 for practice-signal (Signal)",
                &["Adopt, expected generation 4, last step Verified"],
                "Adopted",
                Tone::Good,
            ),
        ]
    );
    assert_eq!(adoptions.adoptions[1].id, "adopt-practice-signal-1");
    let (_, empty) = round_trip::<Answer<AdoptionPage>>("evaluation_adoptions_empty");
    assert!(empty.data.adoptions.is_empty() && empty.data.total == 0);

    // Retraining attempts, times in IST.
    let (status, retraining) = round_trip::<Answer<RetrainingPage>>("evaluation_retraining");
    assert_eq!(status, 200);
    let rows: Vec<_> = retraining
        .data
        .attempts
        .iter()
        .map(|a| says(&evaluation::retraining_row(a)))
        .collect();
    assert_eq!(
        rows,
        [
            row(
                "NIFTY on NSE",
                &[
                    "16 Dec 2026, 10:50:00 IST",
                    "Test accuracy 58.74%, training 61.23%",
                    "Drift 0.21, drifted, took 42.4 seconds",
                    "Test accuracy improved on the incumbent",
                ],
                e::ACCEPTED,
                Tone::Good,
            ),
            row(
                "BANKNIFTY on NSE",
                &[
                    "16 Dec 2026, 09:50:00 IST",
                    "Test accuracy 51.08%, training 58.32%",
                    "Drift 0.04, took 38.0 seconds",
                    "Test accuracy below the incumbent",
                ],
                e::KEPT_OLD,
                Tone::Plain,
            ),
        ]
    );
    let (status, off) = round_trip::<Refusal>("evaluation_retraining_off");
    assert_eq!((status, off.status.as_str()), (503, "unavailable"));

    // Saved models: one ready, the rest each missing or not matching.
    let (status, files) = round_trip::<Answer<ModelFilePage>>("evaluation_model_files");
    assert_eq!(status, 200);
    let files = files.data;
    let rows: Vec<_> = files
        .models
        .iter()
        .map(|f| says(&evaluation::model_file_row(f)))
        .collect();
    let bundle = format!("signal_model_NSE_NIFTY_{}.bundle", "c".repeat(64));
    assert_eq!(
        rows,
        [
            row(
                "advisor.joblib",
                &[
                    "Saved model, written 15 Dec 2026, 10:10:00 IST",
                    e::NO_MANIFEST_EITHER,
                ],
                e::MISSING_ONNX,
                Tone::Warn,
            ),
            row(
                "banknifty_signal.joblib",
                &[
                    "Saved model, written 15 Dec 2026, 10:11:00 IST",
                    "The ONNX copy changed after the manifest was written.",
                ],
                e::MANIFEST_MISMATCH,
                Tone::Bad,
            ),
            row(
                "nifty_signal_v3.joblib",
                &[
                    "Saved model, written 15 Dec 2026, 10:14:00 IST",
                    "LightGBM, 4 features, labels SELL, HOLD, BUY",
                ],
                e::FILES_READY,
                Tone::Good,
            ),
            row(
                "sensex_signal.joblib",
                &["Saved model, written 15 Dec 2026, 10:17:00 IST"],
                e::MISSING_ONNX,
                Tone::Warn,
            ),
            row(
                &bundle,
                &[
                    "Retrained signal bundle, written 15 Dec 2026, 10:19:00 IST",
                    "The manifest is not JSON.",
                ],
                e::MISSING_ONNX,
                Tone::Warn,
            ),
        ]
    );
    assert_eq!(
        evaluation::model_files_summary(&files.models, files.total).value,
        "1 of 5 ready"
    );

    // The Live qualification record: none, held, and run out.
    let (status, none) =
        round_trip::<Answer<LiveQualification>>("evaluation_live_qualification_none");
    assert_eq!(status, 200);
    let shown = evaluation::live_qualification(&none.data);
    assert_eq!(
        lines(&shown),
        [
            line(e::SUITE_LINE, e::NOT_SET_UP, Tone::Plain),
            line(e::RECORD_HELD, e::NONE_HELD, Tone::Plain),
        ]
    );
    assert_eq!(shown[1].detail.as_deref(), Some(e::LIVE_LOCKED));
    let (_, held) = round_trip::<Answer<LiveQualification>>("evaluation_live_qualification");
    let shown = evaluation::live_qualification(&held.data);
    assert_eq!(
        lines(&shown),
        [
            line(
                e::SUITE_LINE,
                "4 cases, a record counts for 10 minutes",
                Tone::Plain
            ),
            line(e::RECORD_HELD, e::QUALIFIED, Tone::Good),
            line(e::MODEL_REVISION, "laya-decision-rev-3", Tone::Plain),
            line(e::POLICY_REVISION, "6d6d6d6d6d6d…", Tone::Plain),
            line(e::EXPIRES, "16 Dec 2026, 10:35:00 IST", Tone::Plain),
        ]
    );
    assert_eq!(
        shown[1].detail,
        Some(format!("On 4 cases. {}", e::LIVE_LOCKED))
    );
    let (_, expired) =
        round_trip::<Answer<LiveQualification>>("evaluation_live_qualification_expired");
    let shown = evaluation::live_qualification(&expired.data);
    assert_eq!(
        shown.last().map(|l| (l.label, l.value.as_str(), l.tone)),
        Some((e::EXPIRES, e::RAN_OUT, Tone::Warn))
    );
}

/// The one-time Upstox feed address, as the engine's route answered it in
/// `packages/core/core/tests/test_native_feed_authorize.py`, which checks the
/// route against these same files.
#[test]
fn reads_the_one_time_feed_address() {
    use flinttrade_view::engine::{AccountReadRefusal, FeedAddress, route};

    assert_eq!(
        route::feed_authorize("upstox", "main"),
        "/api/v1/native/accounts/upstox/main/feed-authorize"
    );
    assert_eq!(
        route::feed_authorize("upstox", "my account"),
        "/api/v1/native/accounts/upstox/my%20account/feed-authorize"
    );

    let (status, answer) = round_trip::<Answer<FeedAddress>>("feed_authorize");
    assert_eq!((status, answer.status.as_str()), (200, "ok"));
    let address = answer.data;
    assert!(address.authorized_redirect_uri.starts_with("wss://"));
    assert_eq!(address.expires_hint_seconds, 30);
    assert_eq!(address.host(), "wss://feed.example.invalid");
    // The one-time code never reaches a log line.
    let debug = format!("{address:?}");
    assert!(!debug.contains("synthetic-one-time-code"), "{debug}");
    assert!(debug.contains("feed.example.invalid"), "{debug}");

    for (name, code) in [
        ("feed_authorize_unsupported", "account_read_unsupported"),
        ("feed_authorize_signed_out", "account_read_unavailable"),
    ] {
        let (status, refusal) = round_trip::<AccountReadRefusal>(name);
        assert_eq!((status, refusal.error.as_str()), (409, code), "{name}");
    }
}

/// The Upstox instrument keys for the desk's live prices, as the engine's
/// route answered them in
/// `packages/core/core/tests/test_native_feed_instruments.py`, which checks
/// the route against these same files.
#[test]
fn reads_the_feed_instruments() {
    use flinttrade_view::engine::{AccountReadRefusal, FeedInstruments, route};
    use time::{Date, Month};

    assert_eq!(
        route::feed_instruments("upstox", "main", "NIFTY"),
        "/api/v1/native/accounts/upstox/main/feed-instruments?underlying=NIFTY"
    );

    let (status, answer) = round_trip::<Answer<FeedInstruments>>("feed_instruments");
    assert_eq!((status, answer.status.as_str()), (200, "ok"));
    let book = answer.data;
    assert_eq!(book.underlying, "NIFTY");
    assert_eq!(book.index.instrument_key, "NSE_INDEX|Nifty 50");
    assert_eq!(book.future.instrument_key, "NSE_FO|49229");
    assert_eq!(
        book.future.expiry,
        Date::from_calendar_date(2026, Month::December, 29).expect("day")
    );
    assert_eq!(
        book.options.expiry,
        Date::from_calendar_date(2026, Month::December, 22).expect("day")
    );
    let strikes: Vec<(Option<u32>, &str, &str)> = book
        .options
        .contracts
        .iter()
        .map(|c| {
            (
                c.strike_rupees(),
                c.kind.as_str(),
                c.instrument_key.as_str(),
            )
        })
        .collect();
    assert_eq!(
        strikes,
        [
            (Some(25_950), "CE", "NSE_FO|50110"),
            (Some(25_950), "PE", "NSE_FO|50111"),
            (Some(26_000), "CE", "NSE_FO|50112"),
            (Some(26_000), "PE", "NSE_FO|50113"),
        ]
    );

    let (status, refusal) = round_trip::<AccountReadRefusal>("feed_instruments_invalid");
    assert_eq!(
        (status, refusal.error.as_str()),
        (400, "account_read_invalid")
    );
}
