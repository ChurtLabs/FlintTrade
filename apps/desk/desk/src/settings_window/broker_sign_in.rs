//! Signing in to a broker from Settings, Brokers, signing an account in
//! again and removing one.
//!
//! The form is drawn from the engine's list of brokers: each way in, and
//! the boxes it asks for. What is typed in a box is held in a wiped buffer
//! ([`SecretEntry`]) and goes only to the engine on this computer, which
//! keeps it encrypted; it is emptied when the sign-in is done, when the
//! form is left, when the engine's session ends and when the desk locks.
//!
//! A broker with a page of its own opens it in the person's browser, never
//! in the desk, and only over HTTPS. The broker sends the person back to
//! the engine; the desk looks at the account every few seconds until it is
//! signed in. Signing in never turns on live orders, and nothing here
//! sends, changes or cancels one.

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::broker_works::{page_still_open, signed_in_since, what_works};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Field, Look},
};
use flinttrade_view::broker_sign_in::{
    CLIENT_ID, Problem, asks_for_id, id_is_good, page_host, site,
};
use flinttrade_view::brokers::masked_id;
use flinttrade_view::engine::{CatalogueBroker, LoginKind, LoginMethod, VaultAccount};
use flinttrade_view::words::broker_sign_in as w;
use gpui_kit::*;
use zeroize::{Zeroize as _, Zeroizing};

use super::{SettingsView, press};
use crate::engine::{
    Reader,
    client::{
        AccountChange, AccountId, BrokerSnapshot, LinkError, Part, PortfolioSnapshot, SignInAsk,
        new_change,
    },
    entry::{Kind, SecretEntry},
    now_ist,
};
use crate::page::{Builder, button, column, noted, state_tone, tab};

/// How often the desk looks whether the person has signed in.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// The widest a box is drawn.
const BOX: f32 = 420.0;

/// The presses, after [`press::BROKER`].
mod on {
    pub const CONNECT: &str = "connect:";
    pub const AGAIN: &str = "again:";
    pub const REMOVE: &str = "remove:";
    pub const WAY: &str = "way:";
    pub const BACK: &str = "back";
    pub const COPY: &str = "copy";
    pub const SITE: &str = "site";
    pub const GO: &str = "go";
    pub const OPEN_PAGE: &str = "open-page";
    pub const REMOVE_YES: &str = "remove-yes";
}

/// The boxes, after [`press::BROKER_FIELD`].
mod boxes {
    pub const ID: &str = "account-id";
    pub const LABEL: &str = "label";
    pub const GIVEN: &str = "given:";
    pub const REDIRECT: &str = "redirect";
}

/// Where the sign-in stands.
enum Step {
    /// The boxes.
    Form,
    /// The broker's page is open in the browser.
    Waiting {
        url: String,
        since: IstDateTime,
        /// The end of the session there was before.
        before: Option<serde_json::Number>,
    },
    /// Signed in: what works, once read.
    Works(Option<Box<PortfolioSnapshot>>),
    /// Asked to remove it.
    Removing,
}

/// One sign-in, or removal, being done.
pub struct SignIn {
    broker: CatalogueBroker,
    way: usize,
    /// The account, when the engine has it already.
    known: Option<AccountId>,
    /// The client id typed for a new one.
    id: String,
    label: String,
    /// What is typed in each of the way's boxes, by its name.
    given: Vec<(String, SecretEntry)>,
    /// Moves when the boxes should empty.
    reset: u64,
    step: Step,
    problem: Option<Problem>,
    copied: bool,
    /// The number of a change whose answer never came: sent again, it is
    /// not done twice.
    unanswered: Option<String>,
    /// What the engine keeps cannot sign it in: every box is needed.
    keys_needed: bool,
    asking: Option<Task<()>>,
    watch: Option<Task<()>>,
}

impl SignIn {
    fn new(broker: CatalogueBroker, known: Option<AccountId>, step: Step) -> Self {
        let mut this = Self {
            broker,
            way: 0,
            known,
            id: String::new(),
            label: String::new(),
            given: Vec::new(),
            reset: 0,
            step,
            problem: None,
            copied: false,
            unanswered: None,
            keys_needed: false,
            asking: None,
            watch: None,
        };
        this.choose(0);
        this
    }

    fn method(&self) -> Option<&LoginMethod> {
        self.broker.auth_methods.get(self.way)
    }

    /// Shows way `i`, its boxes empty.
    fn choose(&mut self, i: usize) {
        if i < self.broker.auth_methods.len() {
            self.way = i;
        }
        self.problem = None;
        self.unanswered = None;
        self.reset += 1;
        self.given = self.method().map_or_else(Vec::new, |method| {
            method
                .fields
                .iter()
                .filter(|field| field.name != CLIENT_ID)
                .map(|field| (field.name.clone(), SecretEntry::new(Kind::Key)))
                .collect()
        });
    }

    /// Wipes what was typed for the broker.
    fn wipe(&mut self) {
        for (_, entry) in &mut self.given {
            entry.clear();
        }
        self.reset += 1;
    }

    /// The account it is for, once its id can be one.
    fn account(&self) -> Option<AccountId> {
        self.known.clone().or_else(|| {
            let id = self.id.trim();
            id_is_good(id).then(|| AccountId {
                adapter: self.broker.adapter_id.clone(),
                account: id.to_owned(),
            })
        })
    }

    fn nothing_typed(&self) -> bool {
        self.given.iter().all(|(_, entry)| entry.is_empty())
    }

    /// Whether every box the way needs has something in it.
    fn filled(&self) -> bool {
        self.method().is_some_and(|method| {
            method.fields.iter().filter(|f| f.required).all(|field| {
                field.name == CLIENT_ID
                    || self
                        .given
                        .iter()
                        .any(|(name, entry)| *name == field.name && !entry.is_empty())
            })
        })
    }

    /// Whether the sign-in can be asked for: every box filled, or none for
    /// an account whose keys the engine keeps.
    fn ready(&self) -> bool {
        self.asking.is_none()
            && self.account().is_some()
            && (self.filled()
                || (self.known.is_some() && !self.keys_needed && self.nothing_typed()))
    }

    /// What goes to the engine: nothing at all, or every box with what the
    /// way always sends.
    fn to_send(&self) -> Vec<(String, Zeroizing<Vec<u8>>)> {
        let Some(method) = self.method().filter(|_| !self.nothing_typed()) else {
            return Vec::new();
        };
        let mut sent: Vec<_> = method
            .credential_defaults
            .iter()
            .map(|(name, value)| (name.clone(), Zeroizing::new(value.clone().into_bytes())))
            .collect();
        sent.extend(
            self.given
                .iter()
                .filter(|(_, entry)| !entry.is_empty())
                .map(|(name, entry)| (name.clone(), entry.copy())),
        );
        if asks_for_id(method)
            && let Some(id) = self.account()
        {
            sent.push((
                CLIENT_ID.to_owned(),
                Zeroizing::new(id.account.into_bytes()),
            ));
        }
        sent
    }

    /// The account as it is named on screen.
    fn shown(&self) -> String {
        let id = self.known.as_ref().map_or("", |id| id.account.as_str());
        format!("{} {}", self.broker.display_name, masked_id(id))
    }
}

/// The engine's accounts and the broker of the one at `i`.
pub(super) fn listed(
    snapshot: &BrokerSnapshot,
    i: usize,
) -> Option<(&VaultAccount, Option<&CatalogueBroker>)> {
    let account = snapshot.accounts.read()?.accounts.get(i)?;
    let broker = snapshot.catalogue.read().and_then(|c| {
        c.brokers
            .iter()
            .find(|b| b.adapter_id == account.adapter_id)
    });
    Some((account, broker))
}

pub(super) fn id_of(account: &VaultAccount) -> AccountId {
    AccountId {
        adapter: account.adapter_id.clone(),
        account: account.account_id.clone(),
    }
}

impl SettingsView {
    /// Leaves the sign-in, what was typed with it.
    pub(super) fn leave_sign_in(&mut self) {
        self.sign_in = None;
        self.brokerage = None;
        self.approving = None;
    }

    /// The desk locked: what was typed goes. A page open in the browser is
    /// still waited for.
    pub(super) fn lock_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        let waits = self
            .sign_in
            .as_ref()
            .is_some_and(|s| matches!(s.step, Step::Waiting { .. }));
        if self.desk.read(cx).desk_lock.read(cx).is_locked() && !waits {
            self.sign_in = None;
        }
    }

    /// A box of the form changed; the posted copy is wiped.
    pub(super) fn broker_typed(
        &mut self,
        name: &str,
        mut text: String,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(sign_in) = self.sign_in.as_mut() {
            match name {
                boxes::ID => sign_in.id.clone_from(&text),
                boxes::LABEL => sign_in.label.clone_from(&text),
                _ => {
                    if let Some((_, entry)) = name
                        .strip_prefix(boxes::GIVEN)
                        .and_then(|name| Some(name.rsplit_once(':')?.0))
                        .and_then(|name| sign_in.given.iter_mut().find(|(n, _)| n == name))
                    {
                        entry.fill(&text);
                    }
                }
            }
            // Another try with other keys is another change.
            sign_in.unanswered = None;
            sign_in.problem = None;
        }
        text.zeroize();
        cx.notify();
    }

    /// A press in the section or on the form.
    pub(super) fn press_broker(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if self.desk.read(cx).desk_lock.read(cx).is_locked() {
            return;
        }
        let snapshot = self.brokers.snapshot();
        if let Some(adapter) = id.strip_prefix(on::CONNECT) {
            let broker = snapshot
                .and_then(|s| s.catalogue.read())
                .and_then(|c| c.brokers.iter().find(|b| b.adapter_id == adapter))
                .filter(|b| b.connectable && !b.auth_methods.is_empty())
                .cloned();
            self.sign_in = broker.map(|broker| SignIn::new(broker, None, Step::Form));
        } else if let Some(i) = id.strip_prefix(on::AGAIN) {
            let found = i
                .parse()
                .ok()
                .and_then(|i| listed(snapshot?, i))
                .and_then(|(account, broker)| Some((id_of(account), broker?.clone())));
            if let Some((account, broker)) = found {
                self.sign_in = Some(SignIn::new(broker, Some(account), Step::Form));
                // The keys are kept as a rule, so this is one press.
                self.ask_sign_in(cx);
            }
        } else if let Some(i) = id.strip_prefix(on::REMOVE) {
            let found = i
                .parse()
                .ok()
                .and_then(|i| listed(snapshot?, i))
                .map(|(account, broker)| (id_of(account), broker.cloned()));
            if let Some((account, broker)) = found {
                let broker = broker.unwrap_or_else(|| CatalogueBroker {
                    display_name: account.adapter.clone(),
                    adapter_id: account.adapter.clone(),
                    connectable: false,
                    requires_static_ip: false,
                    tried_with_real_money: false,
                    native_connect_blockers: Vec::new(),
                    exchanges: Vec::new(),
                    auth_methods: Vec::new(),
                    oauth_redirect_uri: None,
                    sdk_pin: None,
                    sdk_attestation: None,
                });
                self.sign_in = Some(SignIn::new(broker, Some(account), Step::Removing));
            }
        } else if let Some(i) = id.strip_prefix(on::WAY) {
            if let (Some(sign_in), Ok(i)) = (self.sign_in.as_mut(), i.parse())
                && sign_in.asking.is_none()
            {
                sign_in.choose(i);
            }
        } else {
            match id {
                on::BACK => {
                    self.sign_in = None;
                    self.refresh_brokers(cx);
                }
                on::COPY => self.copy_redirect(cx),
                on::SITE => {
                    if let Some(page) = self
                        .sign_in
                        .as_ref()
                        .and_then(|s| site(&s.broker.adapter_id))
                    {
                        cx.open_url(page);
                    }
                }
                on::GO => self.ask_sign_in(cx),
                on::OPEN_PAGE => {
                    if let Some(Step::Waiting { url, .. }) = self.sign_in.as_ref().map(|s| &s.step)
                    {
                        cx.open_url(url);
                    }
                }
                on::REMOVE_YES => self.ask_removal(cx),
                _ => {}
            }
        }
        cx.notify();
    }

    fn copy_redirect(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(sign_in) = self.sign_in.as_mut()
            && let Some(address) = sign_in.broker.oauth_redirect_uri.clone()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(address));
            sign_in.copied = true;
        }
    }

    fn sign_in_reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        let link = self.engine_link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    /// Asks for the sign-in: the broker's page, or at once.
    fn ask_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.sign_in_reader(cx) else {
            return;
        };
        let before = self.brokers.snapshot().and_then(|s| {
            let list = s.accounts.read()?;
            let id = self.sign_in.as_ref()?.account()?;
            let account = list.accounts.iter().find(|a| id_of(a) == id)?;
            (account.has_session == Some(true)).then(|| account.expires_at.clone())?
        });
        // An id the engine has already is that account signing in again.
        let has = |id: &AccountId| {
            self.brokers
                .snapshot()
                .and_then(|s| s.accounts.read())
                .is_some_and(|list| list.accounts.iter().any(|a| id_of(a) == *id))
        };
        let Some((id, fresh)) = self
            .sign_in
            .as_ref()
            .filter(|s| s.ready())
            .and_then(SignIn::account)
            .map(|id| {
                let fresh = !has(&id);
                (id, fresh)
            })
        else {
            return;
        };
        let Some(sign_in) = self.sign_in.as_mut() else {
            return;
        };
        let given = sign_in.to_send();
        let label = sign_in.label.trim().to_owned();
        let by_page = sign_in
            .method()
            .is_some_and(|method| method.kind == LoginKind::Oauth);
        sign_in.problem = None;
        let Some(once) = sign_in.unanswered.take().or_else(new_change) else {
            sign_in.problem = Some(Problem::NotSaved);
            return;
        };
        if !by_page {
            sign_in.unanswered = Some(once.clone());
        }
        let asked = id.clone();
        let job = cx.background_executor().spawn(async move {
            let ask = SignInAsk {
                id: &asked,
                label: &label,
                fresh,
                given: &given,
            };
            if by_page {
                reader
                    .client
                    .broker_page(&reader.session, &ask)
                    .map(|change| match change {
                        AccountChange::Done(url) => AccountChange::Done(Some(url)),
                        AccountChange::Refused(why) => AccountChange::Refused(why),
                    })
            } else {
                reader
                    .client
                    .sign_in_account(&reader.session, &ask, &once)
                    .map(|change| match change {
                        AccountChange::Done(()) => AccountChange::Done(None),
                        AccountChange::Refused(why) => AccountChange::Refused(why),
                    })
            }
        });
        let generation = self.engine_link(cx).read(cx).reader().map(|r| r.generation);
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sign_in_answer(id, before, generation, result, cx);
                cx.notify();
            });
        });
        if let Some(sign_in) = self.sign_in.as_mut() {
            sign_in.asking = Some(task);
        }
    }

    fn sign_in_answer(
        &mut self,
        id: AccountId,
        before: Option<serde_json::Number>,
        generation: Option<u64>,
        result: Result<AccountChange<Option<String>>, LinkError>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(sign_in) = self.sign_in.as_mut() else {
            return;
        };
        sign_in.asking = None;
        match result {
            Ok(AccountChange::Done(page)) => {
                sign_in.unanswered = None;
                sign_in.wipe();
                sign_in.known = Some(id);
                match page {
                    Some(url) if page_host(&url).is_some() => {
                        cx.open_url(&url);
                        sign_in.step = Step::Waiting {
                            url,
                            since: now_ist(),
                            before,
                        };
                        self.watch_sign_in(cx);
                    }
                    Some(_) => sign_in.problem = Some(Problem::BadPage),
                    None => self.show_works(cx),
                }
            }
            Ok(AccountChange::Refused(why)) => {
                sign_in.unanswered = None;
                if matches!(why, Problem::FreshNeeded | Problem::NotFound) {
                    // Said over the boxes, for as long as they are asked for.
                    sign_in.keys_needed = true;
                    sign_in.problem = None;
                } else {
                    sign_in.problem = Some(why);
                }
            }
            Err(error) => {
                sign_in.problem = Some(Problem::NoReply);
                self.link_failed(generation, &error, cx);
            }
        }
    }

    fn link_failed(&self, generation: Option<u64>, error: &LinkError, cx: &mut Context<'_, Self>) {
        if let Some(generation) = generation {
            self.engine_link(cx)
                .update(cx, |link, cx| link.read_failed(generation, error, cx));
        }
    }

    /// Looks every [`LOOK_EVERY`] whether the person has signed in on the
    /// broker's page, until they have, the page no longer counts, or the
    /// form is left (which drops this).
    fn watch_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let Ok(reader) = this.update(cx, |this, cx| this.sign_in_reader(cx)) else {
                    return;
                };
                let Some(reader) = reader else { continue };
                let read = cx
                    .background_executor()
                    .spawn(async move { reader.client.broker_accounts(&reader.session) })
                    .await;
                let Ok(waits) = this.update(cx, |this, cx| {
                    let waits = this.sign_in_seen(read.ok().as_ref(), cx);
                    cx.notify();
                    waits
                }) else {
                    return;
                };
                if !waits {
                    return;
                }
            }
        });
        if let Some(sign_in) = self.sign_in.as_mut() {
            sign_in.watch = Some(task);
        }
    }

    /// What one look found; whether to look again.
    fn sign_in_seen(
        &mut self,
        accounts: Option<&Part<flinttrade_view::engine::VaultAccounts>>,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(sign_in) = self.sign_in.as_mut() else {
            return false;
        };
        let Step::Waiting { since, before, .. } = &sign_in.step else {
            return false;
        };
        let done = accounts
            .and_then(Part::read)
            .and_then(|list| {
                list.accounts
                    .iter()
                    .find(|a| Some(id_of(a)) == sign_in.known)
            })
            .is_some_and(|account| signed_in_since(account, before.as_ref()));
        if done {
            self.show_works(cx);
            return false;
        }
        if !page_still_open(*since, now_ist()) {
            sign_in.step = Step::Form;
            sign_in.problem = Some(Problem::PageExpired);
            return false;
        }
        true
    }

    /// Signed in: reads the account to show what works.
    fn show_works(&mut self, cx: &mut Context<'_, Self>) {
        let reader = self.sign_in_reader(cx);
        let Some(sign_in) = self.sign_in.as_mut() else {
            return;
        };
        sign_in.step = Step::Works(None);
        sign_in.problem = None;
        let (Some(reader), Some(id)) = (reader, sign_in.known.clone()) else {
            return;
        };
        let now = now_ist();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.portfolio(&reader.session, Some(&id), now) });
        sign_in.asking = Some(cx.spawn(async move |this, cx| {
            let read = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(sign_in) = this.sign_in.as_mut() {
                    sign_in.asking = None;
                    match read {
                        Ok(read) => sign_in.step = Step::Works(Some(Box::new(read))),
                        Err(_) => sign_in.step = Step::Works(None),
                    }
                }
                cx.notify();
            });
        }));
    }

    fn ask_removal(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.sign_in_reader(cx) else {
            return;
        };
        let Some(sign_in) = self.sign_in.as_mut() else {
            return;
        };
        let (Some(id), Step::Removing, None) = (&sign_in.known, &sign_in.step, &sign_in.asking)
        else {
            return;
        };
        let id = id.clone();
        sign_in.problem = None;
        let Some(once) = sign_in.unanswered.take().or_else(new_change) else {
            sign_in.problem = Some(Problem::NotSaved);
            return;
        };
        sign_in.unanswered = Some(once.clone());
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.remove_account(&reader.session, &id, &once) });
        sign_in.asking = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(sign_in) = this.sign_in.as_mut() else {
                    return;
                };
                sign_in.asking = None;
                match result {
                    Ok(AccountChange::Done(())) => {
                        this.sign_in = None;
                        this.refresh_brokers(cx);
                    }
                    Ok(AccountChange::Refused(why)) => {
                        sign_in.unanswered = None;
                        sign_in.problem = Some(why);
                    }
                    Err(error) => {
                        sign_in.problem = Some(Problem::NoReply);
                        this.link_failed(Some(generation), &error, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}

/// The press that starts connecting to a broker.
pub(super) fn connect_press(adapter: &str) -> String {
    format!("{}{}{adapter}", press::BROKER, on::CONNECT)
}

/// The press that signs account `i` of the engine's list in again.
pub(super) fn again_press(i: usize) -> String {
    format!("{}{}{i}", press::BROKER, on::AGAIN)
}

/// The press that asks to remove account `i` of the engine's list.
pub(super) fn remove_press(i: usize) -> String {
    format!("{}{}{i}", press::BROKER, on::REMOVE)
}

fn does(id: &str) -> String {
    format!("{}{id}", press::BROKER)
}

fn named(id: &str) -> String {
    format!("{}{id}", press::BROKER_FIELD)
}

/// The sign-in, in place of the section.
pub(super) fn sign_in_page(b: &mut Builder, sign_in: &SignIn) {
    let step = match sign_in.step {
        Step::Form => "form",
        Step::Waiting { .. } => "waiting",
        Step::Works(_) => "works",
        Step::Removing => "removing",
    };
    b.place(format!("{}{step}", press::BROKER));
    match &sign_in.step {
        Step::Form => form(b, sign_in),
        Step::Waiting { url, .. } => waiting(b, sign_in, url),
        Step::Works(read) => works(b, sign_in, read.as_deref()),
        Step::Removing => removing(b, sign_in),
    }
}

fn say_problem(b: &mut Builder, sign_in: &SignIn) {
    if let Some(problem) = sign_in.problem {
        b.text(
            "sign-in-problem",
            problem.words(&sign_in.broker.display_name),
            Tone::Bad,
        );
    }
}

fn form(b: &mut Builder, sign_in: &SignIn) {
    let broker = sign_in.broker.display_name.as_str();
    b.heading(
        "sign-in-heading",
        &sign_in
            .known
            .as_ref()
            .map_or_else(|| w::connect(broker), |_| w::again(broker)),
        sign_in.known.as_ref().map(|id| masked_id(&id.account)),
    )
    .controls(
        "sign-in-back",
        vec![button(&does(on::BACK), w::BACK, Look::Outline, false)],
    );
    untried(b, sign_in);
    let Some(method) = sign_in.method() else {
        return;
    };
    if sign_in.broker.auth_methods.len() > 1 {
        b.controls(
            "sign-in-ways",
            sign_in
                .broker
                .auth_methods
                .iter()
                .enumerate()
                .map(|(i, way)| {
                    tab(
                        &does(&format!("{}{i}", on::WAY)),
                        &way.label,
                        i == sign_in.way,
                    )
                })
                .collect(),
        );
    }
    if !method.description.is_empty() {
        b.text("sign-in-how", method.description.clone(), Tone::Muted);
    }
    let by_page = method.kind == LoginKind::Oauth;
    let page = site(&sign_in.broker.adapter_id);
    if by_page {
        b.heading("sign-in-app", &w::app_heading(broker), None)
            .text("sign-in-app-detail", w::APP_DETAIL, Tone::Plain);
        let mut actions = Vec::new();
        if let Some(address) = &sign_in.broker.oauth_redirect_uri {
            b.field(
                &named(boxes::REDIRECT),
                Field {
                    label: Some(w::REDIRECT_URL.to_owned()),
                    value: Some(address.clone()),
                    readonly: true,
                    width: Some(BOX),
                    ..Field::default()
                },
            );
            let copy = if sign_in.copied {
                w::COPIED
            } else {
                w::COPY_URL
            };
            actions.push(button(&does(on::COPY), copy, Look::Outline, false));
        }
        if page.is_some() {
            let look = Look::Outline;
            actions.push(button(&does(on::SITE), &w::open_site(broker), look, false));
        }
        if !actions.is_empty() {
            b.controls("sign-in-app-actions", actions);
        }
        b.heading("sign-in-keys", w::KEYS_HEADING, None);
    } else {
        b.heading("sign-in-keys", w::DETAILS_HEADING, None);
        if page.is_some() {
            b.controls(
                "sign-in-site",
                vec![button(
                    &does(on::SITE),
                    &w::open_site(broker),
                    Look::Outline,
                    false,
                )],
            );
        }
    }
    entry_boxes(b, sign_in, method);
    if by_page {
        b.heading("sign-in-page", &w::page_heading(broker), None)
            .text("sign-in-page-detail", w::page_detail(broker), Tone::Plain);
    }
    say_problem(b, sign_in);
    let go = if sign_in.asking.is_some() {
        w::SIGNING_IN.to_owned()
    } else if by_page {
        w::go_on(broker)
    } else {
        w::SIGN_IN.to_owned()
    };
    b.controls(
        "sign-in-go",
        vec![button(&does(on::GO), &go, Look::Primary, !sign_in.ready())],
    );
}

/// The client id and name of a new account, then the way's own boxes.
fn entry_boxes(b: &mut Builder, sign_in: &SignIn, method: &LoginMethod) {
    let broker = sign_in.broker.display_name.as_str();
    if sign_in.keys_needed {
        b.text("sign-in-keys-needed", w::FRESH_NEEDED, Tone::Warn);
    } else if sign_in.known.is_some() {
        b.quiet("sign-in-kept", w::KEEP_KEYS);
    } else {
        let id = sign_in.id.trim();
        b.field(
            &named(boxes::ID),
            Field {
                label: Some(w::client_id(broker)),
                error: (!id.is_empty() && !id_is_good(id)).then(|| w::BAD_ID.to_owned()),
                width: Some(BOX),
                ..Field::default()
            },
        );
    }
    for field in method.fields.iter().filter(|f| f.name != CLIENT_ID) {
        let id = format!("{}{}:{}", boxes::GIVEN, field.name, sign_in.way);
        b.field(
            &named(&id),
            Field {
                label: Some(if field.required {
                    field.label.clone()
                } else {
                    w::optional(&field.label)
                }),
                masked: field.secret,
                reset: sign_in.reset,
                submit: Some(does(on::GO)),
                width: Some(BOX),
                ..Field::default()
            },
        );
        if !field.help.is_empty() {
            b.quiet(&format!("help-{id}"), field.help.clone());
        }
    }
    if sign_in.known.is_none() {
        b.field(
            &named(boxes::LABEL),
            Field {
                label: Some(w::LABEL.to_owned()),
                hint: w::LABEL_HINT.to_owned(),
                width: Some(BOX),
                ..Field::default()
            },
        );
    }
    b.quiet("sign-in-keeps", w::KEPT_NOTE);
}

fn waiting(b: &mut Builder, sign_in: &SignIn, url: &str) {
    b.heading(
        "sign-in-heading",
        &w::waiting(&sign_in.broker.display_name),
        None,
    )
    .text("sign-in-waiting", w::WAITING_DETAIL, Tone::Plain);
    if let Some(host) = page_host(url) {
        b.text("sign-in-host", w::page_at(host), Tone::Plain);
    }
    b.controls(
        "sign-in-waiting-actions",
        vec![
            button(&does(on::OPEN_PAGE), w::OPEN_AGAIN, Look::Outline, false),
            button(&does(on::BACK), w::STOP_WAITING, Look::Outline, false),
        ],
    );
}

/// What to know of the broker before its first Live order: that nobody has
/// confirmed one with real money, and that its money is not rupees.
fn untried(b: &mut Builder, sign_in: &SignIn) {
    if !sign_in.broker.tried_with_real_money {
        let words = flinttrade_view::words::brokers::not_tried(&sign_in.broker.display_name);
        b.quiet("sign-in-untried", words);
    }
    if flinttrade_view::brokers::holds_dollars(&sign_in.broker.adapter_id) {
        let words = flinttrade_view::words::brokers::in_dollars(&sign_in.broker.display_name);
        b.quiet("sign-in-dollars", words);
    }
}

fn works(b: &mut Builder, sign_in: &SignIn, read: Option<&PortfolioSnapshot>) {
    b.heading(
        "sign-in-heading",
        &w::connected(&sign_in.broker.display_name),
        sign_in.known.as_ref().map(|id| masked_id(&id.account)),
    );
    untried(b, sign_in);
    match read.and_then(|read| Some((read, read.held.as_ref()?))) {
        Some((read, held)) => {
            b.table(
                "sign-in-works",
                Table {
                    columns: vec![
                        column(w::PART, 160.0, false),
                        column(w::RESULT, 140.0, false),
                        column("", 260.0, true),
                    ],
                    rows: what_works(held, read)
                        .into_iter()
                        .map(|row| {
                            vec![
                                Cell::plain(row.part),
                                Cell::toned(row.result, state_tone(row.tone)),
                                noted(row.detail.unwrap_or_default(), None, Tone::Muted),
                            ]
                        })
                        .collect(),
                },
            );
        }
        None if sign_in.asking.is_some() => {
            b.text("sign-in-checking", w::CHECKING, Tone::Muted);
        }
        None => {
            b.text("sign-in-not-checked", w::NOT_CHECKED, Tone::Warn);
        }
    }
    b.controls(
        "sign-in-done",
        vec![button(&does(on::BACK), w::DONE, Look::Primary, false)],
    );
}

fn removing(b: &mut Builder, sign_in: &SignIn) {
    let busy = sign_in.asking.is_some();
    b.heading("sign-in-heading", &w::remove(&sign_in.shown()), None)
        .text("sign-in-remove", w::REMOVE_DETAIL, Tone::Plain);
    say_problem(b, sign_in);
    b.controls(
        "sign-in-remove-actions",
        vec![
            button(&does(on::BACK), w::REMOVE_NO, Look::Primary, busy),
            button(&does(on::REMOVE_YES), w::REMOVE_YES, Look::Outline, busy),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groww() -> CatalogueBroker {
        serde_json::from_value(serde_json::json!({
            "adapter_id": "groww", "display_name": "Groww", "connectable": true,
            "requires_static_ip": true, "native_connect_blockers": [],
            "exchanges": ["NSE"],
            "auth_methods": [{
                "id": "token", "label": "Access token", "kind": "direct",
                "description": "Paste a token.",
                "fields": [
                    { "name": "client_id", "label": "Client ID", "secret": false },
                    { "name": "access_token", "label": "Access token", "secret": true },
                ],
                "credential_defaults": { "auth_type": "access" },
            }],
        }))
        .expect("a broker")
    }

    fn kept() -> AccountId {
        AccountId {
            adapter: "groww".into(),
            account: "GR11".into(),
        }
    }

    fn sent(sign_in: &SignIn) -> Vec<(String, String)> {
        sign_in
            .to_send()
            .into_iter()
            .map(|(name, value)| (name, String::from_utf8(value.to_vec()).expect("text")))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn a_new_account_needs_its_id_and_every_box() {
        let mut sign_in = SignIn::new(groww(), None, Step::Form);
        assert!(!sign_in.ready());
        sign_in.given[0].1.fill("made-up");
        assert!(!sign_in.ready(), "no client id yet");
        sign_in.id = " GR11 ".into();
        assert!(sign_in.ready());
        let mut sent = sent(&sign_in);
        sent.sort();
        assert_eq!(
            sent,
            [
                ("access_token".to_owned(), "made-up".to_owned()),
                ("auth_type".to_owned(), "access".to_owned()),
                ("client_id".to_owned(), "GR11".to_owned()),
            ]
        );
        sign_in.wipe();
        assert!(sign_in.nothing_typed());
    }

    #[::core::prelude::v1::test]
    fn a_kept_account_signs_in_with_nothing_typed_until_its_keys_do_not_do() {
        let mut sign_in = SignIn::new(groww(), Some(kept()), Step::Form);
        assert!(sign_in.ready());
        assert!(sent(&sign_in).is_empty());
        sign_in.keys_needed = true;
        assert!(!sign_in.ready());
        let mut b = Builder::window();
        sign_in_page(&mut b, &sign_in);
        let page = b.finish();
        assert!(page.blocks.iter().any(|b| b.id == "sign-in-keys-needed"));
        assert!(page.blocks.iter().all(|b| b.id != "sign-in-kept"));
    }

    #[::core::prelude::v1::test]
    fn an_untried_broker_says_so_when_chosen_and_when_connected() {
        let shown = |sign_in: &SignIn, id: &str| {
            let mut b = Builder::window();
            sign_in_page(&mut b, sign_in);
            b.finish().blocks.iter().any(|b| b.id == id)
        };
        let mut sign_in = SignIn::new(groww(), None, Step::Form);
        for step in [Step::Form, Step::Works(None)] {
            sign_in.step = step;
            sign_in.broker.tried_with_real_money = false;
            assert!(shown(&sign_in, "sign-in-untried"));
            sign_in.broker.tried_with_real_money = true;
            assert!(!shown(&sign_in, "sign-in-untried"));
            assert!(!shown(&sign_in, "sign-in-dollars"));
        }
        sign_in.broker.adapter_id = "delta".into();
        assert!(shown(&sign_in, "sign-in-dollars"));
    }

    #[::core::prelude::v1::test]
    fn no_page_shows_a_key_or_a_whole_account_id() {
        let mut sign_in = SignIn::new(groww(), Some(kept()), Step::Form);
        sign_in.given[0].1.fill("made-up");
        for step in [Step::Form, Step::Works(None), Step::Removing] {
            sign_in.step = step;
            let mut b = Builder::window();
            sign_in_page(&mut b, &sign_in);
            let shown = serde_json::to_string(&b.finish()).expect("a page");
            assert!(!shown.contains("made-up") && !shown.contains("GR11"));
        }
    }
}
