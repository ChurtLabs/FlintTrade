//! Settings, Brokers, Approve selling: the depository's approval that a
//! broker needs before it sells shares held
//! ([`flinttrade_desk_core::selling`]). It opens the page the approval is
//! given on, in the user's own browser. The TPIN is typed there and never
//! here, and nothing on this page sells anything.

use flinttrade_desk_core::selling::{Need, Selling, Share, to_approve};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::Look,
};
use flinttrade_view::brokers::{account_name, broker_name};
use flinttrade_view::en_in;
use flinttrade_view::words::selling as w;
use gpui_kit::{Context, Task};

use super::broker_sign_in::{id_of, listed};
use super::{SettingsView, press};
use crate::engine::client::{AccountId, Client, Held, LinkError, Session};
use crate::page::{Builder, button, column, noted};

/// What a press on the page does, after [`press::APPROVE`].
mod on {
    pub const OPEN: &str = "open:";
    pub const BACK: &str = "back";
    pub const PAGE: &str = "page";
    pub const PIN: &str = "pin";
    pub const AGAIN: &str = "again";
}

/// The approval of one account.
pub struct Approving {
    id: AccountId,
    known: Option<Selling>,
    /// What the last press came to, and whether it is good news.
    told: Option<(&'static str, bool)>,
    asking: Option<Task<()>>,
}

/// What the engine is asked.
enum Ask {
    Read,
    Pin,
    Page(Vec<flinttrade_desk_core::selling::ToApprove>),
}

/// Its answer.
enum Told {
    Read(Box<Selling>),
    Pin(Held<()>),
    Page(Held<Option<String>>),
}

impl Ask {
    fn send(self, client: &Client, session: &Session, id: &AccountId) -> Result<Told, LinkError> {
        Ok(match self {
            Self::Read => Told::Read(Box::new(client.selling(session, id)?)),
            Self::Pin => Told::Pin(client.send_pin(session, id)?),
            Self::Page(shares) => Told::Page(client.approval_page(session, id, &shares)?),
        })
    }
}

/// Why there is nothing to show.
const fn why_not<T>(held: &Held<T>) -> Option<&'static str> {
    match held {
        Held::Read(_) => None,
        Held::SignInNeeded => Some(w::SIGN_IN),
        Held::NotAllowed => Some(w::NOT_ALLOWED),
        Held::Unsupported => Some(w::NOT_THERE),
        Held::Closed | Held::NoAnswer => Some(w::NO_ANSWER),
    }
}

impl Approving {
    const fn new(id: AccountId) -> Self {
        Self {
            id,
            known: None,
            told: None,
            asking: None,
        }
    }

    /// Takes an answer; gives the page to open, when that was asked for.
    fn take(&mut self, answer: Result<Told, LinkError>) -> Option<String> {
        self.asking = None;
        let (told, page) = match answer {
            Ok(Told::Read(known)) => {
                self.known = Some(*known);
                (None, None)
            }
            Ok(Told::Pin(held)) => (
                Some(why_not(&held).map_or((w::PIN_SENT, true), |why| (why, false))),
                None,
            ),
            Ok(Told::Page(Held::Read(Some(page)))) => (Some((w::OPENED, true)), Some(page)),
            Ok(Told::Page(Held::Read(None))) => (Some((w::BAD_PAGE, false)), None),
            Ok(Told::Page(held)) => (why_not(&held).map(|why| (why, false)), None),
            Err(_) => (Some((w::NO_ANSWER, false)), None),
        };
        self.told = told;
        page
    }
}

impl SettingsView {
    /// A press on the page, or the one that opens it.
    pub(super) fn press_approve(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        if let Some(i) = id.strip_prefix(on::OPEN) {
            let account = i
                .parse()
                .ok()
                .and_then(|i| listed(self.brokers.snapshot()?, i))
                .map(|(account, _)| id_of(account));
            if let Some(account) = account {
                self.approving = Some(Approving::new(account));
                self.ask_approval(Ask::Read, cx);
            }
        } else if let Some(approving) = &self.approving {
            let shares = approving.known.as_ref().map(Selling::shares);
            match id {
                on::BACK => self.approving = None,
                on::AGAIN => self.ask_approval(Ask::Read, cx),
                on::PIN => self.ask_approval(Ask::Pin, cx),
                on::PAGE => {
                    let ask = to_approve(&shares.unwrap_or_default());
                    if !ask.is_empty() {
                        self.ask_approval(Ask::Page(ask), cx);
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }

    fn ask_approval(&mut self, ask: Ask, cx: &mut Context<'_, Self>) {
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        let Some(approving) = self.approving.as_mut() else {
            return;
        };
        if approving.asking.is_some() {
            return;
        }
        let Some(reader) = reader else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        approving.told = None;
        let (generation, id) = (reader.generation, approving.id.clone());
        let whose = id.clone();
        let job = cx
            .background_executor()
            .spawn(async move { ask.send(&reader.client, &reader.session, &whose) });
        approving.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = &answer {
                    let link = this.engine_link(cx);
                    link.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                let locked = this.desk.read(cx).desk_lock.read(cx).is_locked();
                let open = this.approving.as_mut().filter(|a| a.id == id);
                let page = open.and_then(|approving| approving.take(answer));
                if let Some(page) = page.filter(|_| !locked) {
                    cx.open_url(&page);
                }
                cx.notify();
            });
        }));
    }
}

/// The press that opens account `i`'s page.
pub(super) fn open_press(i: usize) -> String {
    does(&format!("{}{i}", on::OPEN))
}

fn does(id: &str) -> String {
    format!("{}{id}", press::APPROVE)
}

/// The page, in place of the section.
pub(super) fn approve_page(b: &mut Builder, from: &Approving) {
    b.place(does("page"));
    let whose = account_name(&from.id.adapter, &from.id.account);
    let busy = from.asking.is_some();
    b.heading("approve", w::APPROVE, Some(whose)).controls(
        "approve-back",
        vec![button(&does(on::BACK), w::BACK, Look::Outline, false)],
    );
    let again = button(&does(on::AGAIN), w::AGAIN, Look::Outline, busy);
    match &from.known {
        None if busy => {
            b.quiet("approve-reading", w::READING);
        }
        None => {
            b.controls("approve-does", vec![again]);
        }
        Some(known) => match known.need() {
            None => {
                if let Some(why) = why_not(&known.approval) {
                    b.text("approve-why", why, Tone::Warn);
                }
                b.controls("approve-does", vec![again]);
            }
            Some(Need::None) => {
                b.text("approve-why", w::NOT_NEEDED, Tone::Good);
            }
            Some(Need::InTheApp) => {
                let broker = broker_name(&from.id.adapter);
                b.quiet("approve-why", w::in_the_app(broker));
            }
            Some(Need::Page { pin }) => {
                let shares = known.shares();
                let left = to_approve(&shares);
                b.quiet("approve-detail", w::DETAIL);
                let open = button(
                    &does(on::PAGE),
                    w::OPEN,
                    Look::Primary,
                    busy || left.is_empty(),
                );
                let mut does_it = vec![open];
                if pin {
                    let id = does(on::PIN);
                    does_it.push(button(&id, w::SEND_PIN, Look::Outline, busy));
                }
                does_it.push(again);
                b.controls("approve-does", does_it);
                if shares.is_empty() {
                    let why = why_not(&known.holdings).unwrap_or(w::NO_SHARES);
                    b.quiet("approve-none", why);
                } else {
                    if left.is_empty() {
                        b.text("approve-all", w::ALL_APPROVED, Tone::Good);
                    }
                    b.table("approve-shares", share_table(&shares));
                }
                if known.some_unread() {
                    b.quiet("approve-unread", w::SOME_UNREAD);
                }
            }
        },
    }
    // Last, so nothing moves when it comes or goes.
    if let Some((words, good)) = from.told {
        b.text(
            "approve-told",
            words,
            if good { Tone::Good } else { Tone::Bad },
        );
    }
}

fn share_table(shares: &[Share]) -> Table {
    Table {
        columns: vec![
            column(w::SHARE, 220.0, true),
            column(w::HELD, 110.0, false),
            column(w::APPROVED, 150.0, false),
        ],
        rows: shares
            .iter()
            .map(|share| {
                let isin = (share.isin != share.name).then(|| share.isin.clone());
                let approved = share.approved.map_or_else(
                    || noted(w::NOT_SAID, None, Tone::Muted),
                    |units| Cell::plain(en_in::number(units, 0)),
                );
                vec![
                    noted(share.name.as_str(), isin, Tone::Plain),
                    Cell::plain(en_in::number(share.held, 0)),
                    approved,
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn approving(approval: Value) -> Approving {
        let mut approving = Approving::new(AccountId {
            adapter: "dhan".to_owned(),
            account: "1100004821".to_owned(),
        });
        let holdings = json!({"unread": [], "rows": [{"symbol": "TCS", "exchange": "NSE",
            "isin": "INE467B01029", "quantity": "10", "awaiting_delivery": "0",
            "pledged": "0"}]});
        let read = Selling {
            approval: Held::Read(serde_json::from_value(approval).expect("reads")),
            holdings: Held::Read(serde_json::from_value(holdings).expect("reads")),
        };
        assert_eq!(approving.take(Ok(Told::Read(Box::new(read)))), None);
        approving
    }

    fn page(approving: &Approving) -> String {
        let mut b = Builder::window();
        approve_page(&mut b, approving);
        serde_json::to_string(&b.finish()).expect("json")
    }

    #[::core::prelude::v1::test]
    fn each_way_of_approving_has_its_own_page() {
        let on_a_page = json!({"needed": true, "way": "page", "pin": true, "shares": null});
        let shown = page(&approving(on_a_page));
        assert!(shown.contains(w::OPEN) && shown.contains(w::SEND_PIN));
        assert!(shown.contains("TCS") && !shown.contains("1100004821"));

        let in_the_app = json!({"needed": null, "way": "brokers_app", "pin": false});
        let shown = page(&approving(in_the_app));
        assert!(shown.contains("Dhan's own app") && !shown.contains(w::OPEN));

        let standing = json!({"needed": false, "way": "page", "pin": true});
        let shown = page(&approving(standing));
        assert!(shown.contains(w::NOT_NEEDED) && !shown.contains(w::SEND_PIN));
    }

    #[::core::prelude::v1::test]
    fn an_answer_gives_the_page_to_open_or_says_why_not() {
        let mut from = approving(json!({"needed": true, "way": "page"}));
        let url = "https://broker.example/approve".to_owned();
        let opened = from.take(Ok(Told::Page(Held::Read(Some(url.clone())))));
        assert_eq!(opened, Some(url));
        assert!(page(&from).contains(w::OPENED));
        assert_eq!(from.take(Ok(Told::Page(Held::Read(None)))), None);
        assert!(page(&from).contains(w::BAD_PAGE));
        assert_eq!(from.take(Ok(Told::Pin(Held::SignInNeeded))), None);
        assert!(page(&from).contains(w::SIGN_IN));
        assert_eq!(from.take(Err(LinkError::NotRunning)), None);
        assert!(page(&from).contains(w::NO_ANSWER));
    }
}
