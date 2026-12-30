//! The Studio window: the desk's connection to Unsloth Studio, its
//! Assistant and training.
//!
//! A window of its own, as the Journal and Automation are, opened from the
//! top bar's menu and the profile menu, or with its shortcut. It has seven
//! tabs:
//!
//! - Connection: Studio's address and an API key made in Studio, with
//!   Connect, Disconnect, Read again and Open Studio in browser, and a
//!   status line (Not connected, Connected, Address refused with why, Key
//!   refused with why, an inference-only key included, Studio not
//!   reachable). While connected it shows Studio's release against the one
//!   the desk was written for, its health, the computer it runs on and each
//!   graphics card. The user installs and runs Studio with Studio's own
//!   installer; the desk only connects to it.
//! - Assistant: the models in Studio, loaded or not, with Load and Unload
//!   (sent with the engine key), and the chat with the model in use (sent
//!   with the Assistant's key), shared with every Assistant widget.
//! - Train: fine-tune a model, or a decision model, in Studio on a dataset
//!   file from this computer, with Start, Stop, the run's progress and
//!   loss, the GPU and the last runs (sent with the engine key). It drives
//!   Studio only; the Laya sidecar is untouched.
//! - Decision model: the models Studio's Decision API can serve, the
//!   user's own fine-tunes included, each with its size, its fit on an 8 GB
//!   graphics card, where it runs (and whether training or chat holds the
//!   GPU now) and its licence, with Use this model, which changes the model
//!   in Studio outside market hours only ([`crate::studio::decision`]).
//!   Non-commercial models show their licence and are never chosen for the
//!   user. It changes Studio's settings only; it places no order.
//! - Models: a GGUF model's quantisations in Studio, each with its size,
//!   whether it fits the graphics card's free memory and whether it is on
//!   disk, with Download (and its progress), Cancel and Load for the
//!   Assistant, and llama.cpp's release with Update llama.cpp, which is
//!   live only outside market hours and with no training run
//!   ([`crate::studio::models`]). Deleting models stays in Studio's own
//!   screens.
//! - Documents: Studio's knowledge bases with their documents and how many
//!   are indexed, a search of the one chosen showing the best passages with
//!   their file, page and score, and Studio's latest data recipe run
//!   ([`crate::studio::documents`]). Adding documents and building recipes
//!   stay in Studio's own screens.
//! - Media: the speech models on Studio's computer, loading one on the
//!   processor, a recorded journal note turned into text, and which image,
//!   video and speech models Studio holds ([`crate::studio::media`]).
//!   Making pictures, video and other audio stays in Studio's own screens.
//!
//! The window only shows [`crate::studio::StudioRunner`], the Assistant's
//! [`crate::studio::chat::Conversation`] and [`crate::studio::train::Training`]
//! and presses their buttons; closing it changes nothing, and the desk stays
//! connected until Disconnect or until it quits. The key box is masked: the
//! page never sends its text back, what is typed is held here only until
//! Connect (wiped when replaced, taken or dropped), and the box is emptied
//! as soon as Connect is pressed; the key is never saved. The address is
//! saved with the desk's settings. Nothing here places an order, and the
//! Assistant has no tools. Every word comes from
//! [`flinttrade_view::studio`], [`flinttrade_view::assistant`] and
//! [`flinttrade_view::training`].
//!
//! The window's contents are an NSH page ([`crate::screen_host`]) inside
//! the GPUI Kit window, which keeps its Practice frame and its Close
//! shortcut; the view keeps what is typed and works out the page, and a
//! press on the page comes back here.

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Field, Look, Page, Part},
};
use flinttrade_studio::address::SUGGESTED;
use flinttrade_view::assistant::{self as chat_model, ModelRow};
use flinttrade_view::decision_model::{self as picker, PickerRow};
use flinttrade_view::documents::{self as docs, BaseRow, DocsButtons, HitRow};
use flinttrade_view::media::{self as media_model, MediaButtons, SpeechRow};
use flinttrade_view::models::{self as shelf, QuantRow, ShelfButtons};
use flinttrade_view::studio::{self as model, StudioStatus};
use flinttrade_view::training::Method;
use flinttrade_view::words::assistant as aw;
use flinttrade_view::words::decision_model as dw;
use flinttrade_view::words::documents as docw;
use flinttrade_view::words::media as medw;
use flinttrade_view::words::models as mw;
use flinttrade_view::words::studio as w;
use flinttrade_view::words::training as tw;
use gpui_kit::*;
use zeroize::Zeroizing;

use flinttrade_core::safety::decision_model::PINNED_LAYA_FOLDER;
use flinttrade_desk_core::studio::orders;

use crate::{
    app::Desk,
    page::{Builder, button, column, noted, state_tone, tab},
    panels::assistant,
    screen_host::{self, Mount, ScreenPanel},
    settings::Prefs,
    shortcuts::{CloseStudio, STUDIO_CONTEXT},
    studio::{StudioRunner, decision::Activity},
    train_view::{self, TrainForm},
};

/// The chat's height on the page.
const CHAT_H: f32 = 420.0;

/// The window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The address, the key, Connect and Disconnect.
    Connection,
    /// The models and the chat.
    Assistant,
    /// Fine-tuning a model.
    Train,
    /// Which model admits new orders.
    DecisionModel,
    /// A model's quantisations, downloads and loading.
    Models,
    /// Knowledge bases, a search, the latest recipe run.
    Documents,
    /// Speech to text for journal notes, and what Studio holds.
    Media,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Connection,
        Self::Assistant,
        Self::Models,
        Self::Train,
        Self::DecisionModel,
        Self::Documents,
        Self::Media,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Connection => w::CONNECTION_TAB,
            Self::Assistant => aw::TAB,
            Self::Train => tw::TAB,
            Self::DecisionModel => dw::TAB,
            Self::Models => mw::TAB,
            Self::Documents => docw::TAB,
            Self::Media => medw::TAB,
        }
    }
}

/// What the window's boxes, buttons and cells post.
mod press {
    pub const TAB: &str = "tab:";
    pub const ADDRESS: &str = "studio-address";
    pub const KEY: &str = "studio-key";
    pub const CONNECT: &str = "studio-connect";
    pub const DISCONNECT: &str = "studio-disconnect";
    pub const OPEN: &str = "studio-open";
    pub const READ_AGAIN: &str = "studio-read-again";
    pub const MODELS_REFRESH: &str = "assistant-refresh";
    pub const CHOOSE: &str = "assistant-choose:";
    pub const LOAD: &str = "assistant-load:";
    pub const UNLOAD: &str = "assistant-unload:";
    pub const DECISION_REFRESH: &str = "decision-refresh";
    pub const DECISION_USE: &str = "decision-use:";
    pub const DECISION_FOLDER: &str = "decision-folder";
    pub const DECISION_PICK: &str = "decision-pick";
    pub const DECISION_CHECK: &str = "decision-check";
    pub const MODELS_REPO: &str = "models-repo";
    pub const MODELS_SHOW: &str = "models-show";
    pub const SHELF_REFRESH: &str = "models-refresh";
    pub const MODELS_DOWNLOAD: &str = "models-download:";
    pub const MODELS_CANCEL: &str = "models-cancel";
    pub const MODELS_LOAD: &str = "models-load:";
    pub const MODELS_UPDATE: &str = "models-update-llama";
    pub const DOCS_REFRESH: &str = "docs-refresh";
    pub const DOCS_CHOOSE: &str = "docs-choose:";
    pub const DOCS_QUERY: &str = "docs-query";
    pub const DOCS_SEARCH: &str = "docs-search";
    pub const MEDIA_REFRESH: &str = "media-refresh";
    pub const MEDIA_LOAD: &str = "media-load:";
    pub const MEDIA_FILE: &str = "media-file";
    pub const MEDIA_TRANSCRIBE: &str = "media-transcribe";
}

/// The Studio window's root view.
pub struct StudioView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    /// The address as typed.
    address: String,
    /// Moves when the address box should take [`Self::address`] again.
    address_reset: u64,
    /// The key as typed, held only until Connect; wiped when replaced,
    /// taken or dropped.
    key: Zeroizing<String>,
    /// Moves when the key box should empty.
    key_reset: u64,
    /// How many messages this window's chat box sent: its box empties
    /// when this moves.
    cleared: u64,
    train: TrainForm,
    /// The Models tab's repo box, as typed.
    repo: String,
    /// The Documents tab's search box, as typed.
    query: String,
    /// The Media tab's recording box, as typed.
    recording: String,
    /// The box for the folder of the decision model's files.
    folder: FolderBox,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl StudioView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let studio = desk.read(cx).studio.clone();
        let appearance = desk.read(cx).appearance.clone();
        let assistant = desk.read(cx).assistant.clone();
        let training = desk.read(cx).training.clone();
        let decision_models = desk.read(cx).decision_models.clone();
        let ai_orders = desk.read(cx).ai_orders.clone();
        let models = desk.read(cx).models.clone();
        let documents = desk.read(cx).documents.clone();
        let media = desk.read(cx).media.clone();
        let subs = vec![
            cx.observe(&media, |_, _, cx| cx.notify()),
            cx.observe(&models, |_, _, cx| cx.notify()),
            cx.observe(&documents, |_, _, cx| cx.notify()),
            cx.observe(&decision_models, |_, _, cx| cx.notify()),
            cx.observe(&ai_orders, |_, _, cx| cx.notify()),
            cx.observe(&studio, |_, _, cx| cx.notify()),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&assistant, |_, _, cx| cx.notify()),
            cx.observe(&training, |_, _, cx| cx.notify()),
        ];
        let address = studio.read(cx).address_text();
        let folder = FolderBox {
            typed: desk.read(cx).prefs.decision_folder.clone(),
            ..FolderBox::default()
        };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            focus,
            tab: Tab::Connection,
            address,
            address_reset: 0,
            key: Zeroizing::new(String::new()),
            key_reset: 0,
            cleared: 0,
            train: TrainForm::new(training),
            repo: String::new(),
            query: String::new(),
            recording: String::new(),
            folder,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        }
    }

    fn studio(&self, cx: &App) -> Entity<StudioRunner> {
        self.desk.read(cx).studio.clone()
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<'_, Self>) {
        self.tab = tab;
        if tab == Tab::Train {
            self.train.training.update(cx, |t, cx| t.refresh(cx));
        }
        if tab == Tab::Models {
            let models = self.desk.read(cx).models.clone();
            if let Some(repo) = models.read(cx).repo() {
                self.repo = repo.to_owned();
            }
            models.update(cx, |m, cx| m.refresh(cx));
        }
        if tab == Tab::DecisionModel {
            let models = self.desk.read(cx).decision_models.clone();
            models.update(cx, |m, cx| m.refresh(cx));
        }
        if tab == Tab::Documents {
            let documents = self.desk.read(cx).documents.clone();
            documents.update(cx, |d, cx| d.refresh(cx));
        }
        if tab == Tab::Media {
            let media = self.desk.read(cx).media.clone();
            media.update(cx, |m, cx| m.refresh(cx));
        }
        cx.notify();
    }

    /// Connect: the typed key is taken out of the view and its box emptied
    /// at once, and the address, when it passes its rules, is saved with
    /// the settings and written back tidied.
    fn connect(&mut self, cx: &mut Context<'_, Self>) {
        let studio = self.studio(cx);
        if !model::buttons(studio.read(cx).connection()).connect {
            return;
        }
        // The runner wipes the key whatever happens.
        let key = std::mem::take(&mut *self.key);
        self.key_reset += 1;
        cx.notify();
        let Some(address) = studio.update(cx, |s, cx| s.connect(&self.address, key, cx)) else {
            return;
        };
        let url = address.base_url();
        if self.address != url {
            self.address.clone_from(&url);
            self.address_reset += 1;
        }
        let prefs = self.desk.read(cx).prefs.clone();
        if prefs.studio_url != url {
            self.desk.update(cx, |desk, cx| {
                desk.set_prefs(
                    Prefs {
                        studio_url: url,
                        ..prefs
                    },
                    cx,
                );
            });
        }
    }

    /// Saves the folder of the decision model's files and has the engine
    /// read them.
    fn check_files(&mut self, cx: &mut Context<'_, Self>) {
        let ai_orders = self.desk.read(cx).ai_orders.clone();
        if self.folder.typed.trim().is_empty() || !ai_orders.read(cx).takes_folder(cx) {
            return;
        }
        let Some(folder) = orders::folder(&self.folder.typed) else {
            self.folder.problem = Some(dw::not_the_folder(PINNED_LAYA_FOLDER));
            cx.notify();
            return;
        };
        self.folder.problem = None;
        if self.folder.typed != folder {
            self.folder.typed.clone_from(&folder);
            self.folder.reset += 1;
        }
        let prefs = self.desk.read(cx).prefs.clone();
        if prefs.decision_folder != folder {
            let decision_folder = folder.clone();
            self.desk.update(cx, |desk, cx| {
                desk.set_prefs(
                    Prefs {
                        decision_folder,
                        ..prefs
                    },
                    cx,
                );
            });
        }
        ai_orders.update(cx, |a, cx| a.check_files(folder, cx));
        cx.notify();
    }

    /// Opens the system's window for choosing that folder.
    fn pick_folder(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(dw::PICK_FOLDER.into()),
        });
        self.folder.picking = Some(cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.folder.picking = None;
                match picked {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            this.folder.typed = path.display().to_string();
                            this.folder.reset += 1;
                            this.check_files(cx);
                        }
                    }
                    // Closed without choosing one.
                    Ok(Ok(None)) => {}
                    Ok(Err(_)) | Err(_) => {
                        this.folder.problem = Some(dw::NO_PICKER.to_owned());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn open_in_browser(&self, cx: &mut Context<'_, Self>) {
        if let Some(url) = self.studio(cx).read(cx).browser_url() {
            cx.open_url(&url);
        }
    }

    /// The window's page: the title, what Studio is, the tabs and the tab.
    fn page(&self, cx: &App) -> Page {
        let mut b = Builder::window();
        b.title("title", w::TITLE)
            .quiet("about", w::ABOUT)
            .controls(
                "tabs",
                Tab::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, &t)| tab(&format!("{}{i}", press::TAB), t.name(), t == self.tab))
                    .collect(),
            )
            .rule("tabs-rule");
        match self.tab {
            Tab::Connection => {
                let runner = self.studio(cx).read(cx);
                connection(
                    &mut b,
                    &runner.status(),
                    runner.can_read_again(),
                    &self.address,
                    self.address_reset,
                    self.key_reset,
                );
            }
            Tab::Assistant => {
                let conversation = self.desk.read(cx).assistant.read(cx);
                let status = conversation.status();
                models(
                    &mut b,
                    &chat_model::model_rows(conversation.models(), &status),
                    chat_model::chat_buttons(&status, false, false).refresh,
                );
                b.add(
                    "chat",
                    Part::Chat {
                        chat: Box::new(assistant::screen(
                            &status,
                            conversation.turns(),
                            self.cleared,
                        )),
                        height: CHAT_H,
                    },
                );
            }
            Tab::Train => self.train.draw(&mut b, cx),
            Tab::Models => {
                let models = self.desk.read(cx).models.read(cx);
                let state = models.state(cx);
                models_tab(
                    &mut b,
                    &ModelsView {
                        repo: &self.repo,
                        rows: &shelf::quant_rows(&models.quants(cx), &state),
                        lines: &shelf::shelf_lines(&state),
                        buttons: shelf::shelf_buttons(&state),
                        shown: state.repo.is_some(),
                        reading: state.reading,
                        problem: models.problem(),
                    },
                );
            }
            Tab::DecisionModel => {
                let models = self.desk.read(cx).decision_models.read(cx);
                let list = models.models();
                let state = models.state(cx);
                let ai_orders = self.desk.read(cx).ai_orders.read(cx);
                decision_models(
                    &mut b,
                    &picker::picker_rows(&list, &state),
                    &std::iter::once(ai_orders.line())
                        .chain(ai_orders.files_line(cx))
                        .chain(picker::picker_lines(&list, &state))
                        .collect::<Vec<_>>(),
                    &DecisionNotes {
                        refresh: models.reachable(),
                        busy: models.activity(),
                        problem: models.problem(),
                        folder: ai_orders.takes_folder(cx).then_some((
                            &self.folder,
                            self.desk.read(cx).prefs.decision_folder.as_str(),
                        )),
                    },
                );
            }
            Tab::Documents => {
                let documents = self.desk.read(cx).documents.read(cx);
                let state = documents.state();
                documents_tab(
                    &mut b,
                    &DocsView {
                        query: &self.query,
                        bases: &docs::base_rows(documents.bases(), &state),
                        hits: documents.hits().map(docs::hit_rows).as_deref(),
                        recipe: docs::recipe_line(documents.recipe()),
                        buttons: docs::docs_buttons(&state),
                        reading: state.reading,
                        searching: state.searching,
                        chosen: state.chosen.is_some(),
                        unavailable: state.unavailable.as_deref(),
                        problem: documents.problem(),
                    },
                );
            }
            Tab::Media => {
                let media = self.desk.read(cx).media.read(cx);
                let state = media.state();
                media_tab(
                    &mut b,
                    &MediaView {
                        recording: &self.recording,
                        rows: &media_model::speech_rows(media.models(), &state),
                        held: &media_model::held_lines(media.held()),
                        heard: media
                            .heard()
                            .map(|h| (h.text.clone(), media_model::heard(h.seconds, &h.model))),
                        buttons: media_model::media_buttons(&state, media.models()),
                        reading: state.reading,
                        loading: state.loading,
                        transcribing: state.transcribing,
                        problem: media.problem(),
                    },
                );
            }
        }
        b.finish()
    }
}

/// The Connection tab: the address and key boxes, Connect, Disconnect and
/// Open in browser, and how the connection stands.
fn connection(
    b: &mut Builder,
    status: &StudioStatus,
    read_again: bool,
    address: &str,
    address_reset: u64,
    key_reset: u64,
) {
    let buttons = model::buttons(status.connection);
    let main = |on: bool| if on { Look::Primary } else { Look::Outline };
    b.quiet("safety", w::SAFETY_NOTE)
        .field(
            press::ADDRESS,
            Field {
                label: Some(w::ADDRESS_BOX.to_owned()),
                hint: SUGGESTED.to_owned(),
                value: Some(address.to_owned()),
                submit: Some(press::CONNECT.to_owned()),
                reset: address_reset,
                width: Some(420.0),
                ..Field::default()
            },
        )
        .field(
            press::KEY,
            Field {
                label: Some(w::KEY_BOX.to_owned()),
                hint: w::KEY_HINT.to_owned(),
                // Never sent: the box keeps what is typed itself.
                value: None,
                masked: true,
                submit: Some(press::CONNECT.to_owned()),
                reset: key_reset,
                width: Some(420.0),
                ..Field::default()
            },
        )
        .quiet("key-detail", w::KEY_BOX_DETAIL)
        .controls(
            "actions",
            vec![
                button(
                    press::CONNECT,
                    w::CONNECT,
                    main(!buttons.disconnect),
                    !buttons.connect,
                ),
                button(
                    press::DISCONNECT,
                    w::DISCONNECT,
                    Look::Outline,
                    !buttons.disconnect,
                ),
                button(
                    press::READ_AGAIN,
                    w::REFRESH,
                    Look::Outline,
                    !(buttons.refresh && read_again),
                ),
                button(press::OPEN, w::OPEN, main(buttons.open), !buttons.open),
            ],
        )
        .line_list("lines", &model::connection_lines(status))
        .quiet("another-machine", w::ANOTHER_MACHINE);
}

/// The Assistant tab's models: each with Use for chat, Load and Unload
/// while each is live.
fn models(b: &mut Builder, rows: &[ModelRow], refresh: bool) {
    b.heading("models", aw::MODELS, None).controls(
        "models-refresh",
        vec![button(
            press::MODELS_REFRESH,
            aw::REFRESH,
            Look::Outline,
            !refresh,
        )],
    );
    if rows.is_empty() {
        b.quiet("no-models", aw::NO_MODELS);
    } else {
        let live = |on: bool, label: &str, prefix: &str, id: &str| {
            if on {
                Cell::press(label, format!("{prefix}{id}"))
            } else {
                Cell::toned(label, Tone::Muted)
            }
        };
        b.table(
            "model-rows",
            Table {
                columns: vec![
                    column("", 260.0, true),
                    column("", 110.0, false),
                    column("", 110.0, false),
                    column("", 80.0, false),
                    column("", 90.0, false),
                ],
                rows: rows
                    .iter()
                    .map(|row| {
                        vec![
                            noted(row.id.clone(), row.detail.clone(), Tone::Plain),
                            Cell::toned(
                                if row.chosen { aw::CHOSEN } else { row.state },
                                state_tone(row.tone),
                            ),
                            live(row.can_choose, aw::CHOOSE, press::CHOOSE, &row.id),
                            live(row.can_load, aw::LOAD, press::LOAD, &row.id),
                            live(row.can_unload, aw::UNLOAD, press::UNLOAD, &row.id),
                        ]
                    })
                    .collect(),
            },
        );
    }
    b.quiet("models-detail", aw::MODELS_DETAIL);
}

/// What the Models tab shows.
struct ModelsView<'a> {
    repo: &'a str,
    rows: &'a [QuantRow],
    lines: &'a [flinttrade_view::system::Line],
    buttons: ShelfButtons,
    shown: bool,
    reading: bool,
    problem: Option<&'a str>,
}

/// The Models tab: the repo box, the lines (free graphics memory, the
/// download, llama.cpp), and each quantisation with Download, Cancel and
/// Load while each is live.
fn models_tab(b: &mut Builder, view: &ModelsView<'_>) {
    b.quiet("models-about", mw::ABOUT)
        .field(
            press::MODELS_REPO,
            Field {
                label: Some(mw::REPO_BOX.to_owned()),
                hint: mw::REPO_HINT.to_owned(),
                value: Some(view.repo.to_owned()),
                submit: Some(press::MODELS_SHOW.to_owned()),
                width: Some(420.0),
                ..Field::default()
            },
        )
        .quiet("models-repo-detail", mw::REPO_DETAIL)
        .controls(
            "models-actions",
            vec![
                button(
                    press::MODELS_SHOW,
                    mw::SHOW,
                    Look::Primary,
                    !view.buttons.show || view.repo.trim().is_empty(),
                ),
                button(
                    press::SHELF_REFRESH,
                    mw::REFRESH,
                    Look::Outline,
                    !view.buttons.show,
                ),
                button(
                    press::MODELS_UPDATE,
                    mw::UPDATE_LLAMA,
                    Look::Outline,
                    !view.buttons.update_llama,
                ),
            ],
        )
        .line_list("models-lines", view.lines);
    if let Some(problem) = view.problem {
        b.warning("models-problem", problem.to_owned());
    }
    if view.reading {
        b.quiet("models-reading", mw::READING);
    }
    if view.shown {
        b.heading("models-quants", mw::QUANTS, None);
        if view.rows.is_empty() && !view.reading {
            b.quiet("models-none", mw::NO_QUANTS);
        } else {
            let live = |on: bool, label: &str, id: String| {
                if on {
                    Cell::press(label, id)
                } else {
                    Cell::toned(label, Tone::Muted)
                }
            };
            let toned = |(text, tone): (&str, flinttrade_view::system::Tone)| {
                Cell::toned(text, state_tone(tone))
            };
            b.table(
                "models-rows",
                Table {
                    columns: vec![
                        column("", 120.0, true),
                        column("", 90.0, false),
                        column("", 220.0, false),
                        column("", 140.0, false),
                        column("", 90.0, false),
                        column("", 80.0, false),
                        column("", 70.0, false),
                    ],
                    rows: view
                        .rows
                        .iter()
                        .map(|row| {
                            vec![
                                Cell::toned(row.quant.clone(), Tone::Plain),
                                Cell::toned(row.size.clone(), Tone::Muted),
                                toned(row.fit),
                                toned(row.state),
                                live(
                                    row.can_download,
                                    mw::DOWNLOAD,
                                    format!("{}{}", press::MODELS_DOWNLOAD, row.quant),
                                ),
                                live(row.can_cancel, mw::CANCEL, press::MODELS_CANCEL.to_owned()),
                                live(
                                    row.can_load,
                                    mw::LOAD,
                                    format!("{}{}", press::MODELS_LOAD, row.quant),
                                ),
                            ]
                        })
                        .collect(),
                },
            );
        }
        b.quiet("models-fit-detail", mw::FIT_DETAIL);
    }
    b.quiet("models-no-delete", mw::NO_DELETE);
}

/// What the Documents tab shows.
struct DocsView<'a> {
    query: &'a str,
    bases: &'a [BaseRow],
    hits: Option<&'a [HitRow]>,
    recipe: flinttrade_view::system::Line,
    buttons: DocsButtons,
    reading: bool,
    searching: bool,
    chosen: bool,
    unavailable: Option<&'a str>,
    problem: Option<&'a str>,
}

/// The Documents tab: Refresh, the knowledge bases with Search this, the
/// search box and its results, and the latest data recipe run.
fn documents_tab(b: &mut Builder, view: &DocsView<'_>) {
    b.quiet("docs-about", docw::ABOUT)
        .controls(
            "docs-actions",
            vec![button(
                press::DOCS_REFRESH,
                docw::REFRESH,
                Look::Outline,
                !view.buttons.refresh,
            )],
        )
        .line_list("docs-recipe", std::slice::from_ref(&view.recipe));
    if let Some(problem) = view.problem {
        b.warning("docs-problem", problem.to_owned());
    }
    if let Some(why) = view.unavailable {
        let why = if why.is_empty() {
            docw::UNAVAILABLE
        } else {
            why
        };
        b.warning("docs-unavailable", why.to_owned());
    }
    if view.reading {
        b.quiet("docs-reading", docw::READING);
    }
    b.heading("docs-bases", docw::BASES, None);
    if view.bases.is_empty() && !view.reading {
        b.quiet("docs-none", docw::NO_BASES);
        return;
    }
    let toned =
        |(text, tone): (&str, flinttrade_view::system::Tone)| Cell::toned(text, state_tone(tone));
    b.table(
        "docs-base-rows",
        Table {
            columns: vec![
                column("", 260.0, true),
                column("", 220.0, false),
                column("", 110.0, false),
                column("", 130.0, false),
            ],
            rows: view
                .bases
                .iter()
                .map(|row| {
                    vec![
                        Cell::toned(row.name.clone(), Tone::Plain),
                        Cell::toned(row.counts.clone(), Tone::Muted),
                        toned(row.state),
                        if row.can_choose {
                            Cell::press(docw::CHOOSE, format!("{}{}", press::DOCS_CHOOSE, row.id))
                        } else if row.chosen {
                            Cell::toned(docw::CHOSEN, Tone::Muted)
                        } else {
                            Cell::toned(docw::CHOOSE, Tone::Muted)
                        },
                    ]
                })
                .collect(),
        },
    );
    if !view.chosen {
        b.quiet("docs-choose-first", docw::CHOOSE_FIRST);
        return;
    }
    b.field(
        press::DOCS_QUERY,
        Field {
            label: Some(docw::SEARCH_BOX.to_owned()),
            hint: docw::SEARCH_HINT.to_owned(),
            value: Some(view.query.to_owned()),
            submit: Some(press::DOCS_SEARCH.to_owned()),
            width: Some(420.0),
            ..Field::default()
        },
    )
    .controls(
        "docs-search-actions",
        vec![button(
            press::DOCS_SEARCH,
            docw::SEARCH,
            Look::Primary,
            !view.buttons.search || view.query.trim().is_empty(),
        )],
    )
    .quiet("docs-search-detail", docw::SEARCH_DETAIL);
    if view.searching {
        b.quiet("docs-searching", docw::SEARCHING);
    }
    let Some(hits) = view.hits else {
        return;
    };
    b.heading("docs-results", docw::RESULTS, None);
    if hits.is_empty() {
        b.quiet("docs-no-results", docw::NO_RESULTS);
        return;
    }
    b.table(
        "docs-hit-rows",
        Table {
            columns: vec![
                column("", 230.0, true),
                column("", 60.0, false),
                column("", 520.0, false),
            ],
            rows: hits
                .iter()
                .map(|row| {
                    vec![
                        Cell::toned(row.place.clone(), Tone::Plain),
                        Cell::toned(row.score.clone(), Tone::Muted),
                        Cell::toned(row.text.clone(), Tone::Plain),
                    ]
                })
                .collect(),
        },
    );
}

/// What the Media tab shows.
struct MediaView<'a> {
    recording: &'a str,
    rows: &'a [SpeechRow],
    held: &'a [flinttrade_view::system::Line],
    heard: Option<(String, String)>,
    buttons: MediaButtons,
    reading: bool,
    loading: bool,
    transcribing: bool,
    problem: Option<&'a str>,
}

/// The Media tab: Refresh and what Studio holds, the speech models with
/// Load on processor, the recording box with Transcribe, and the text.
fn media_tab(b: &mut Builder, view: &MediaView<'_>) {
    b.quiet("media-about", medw::ABOUT).controls(
        "media-actions",
        vec![button(
            press::MEDIA_REFRESH,
            medw::REFRESH,
            Look::Outline,
            !view.buttons.refresh,
        )],
    );
    if let Some(problem) = view.problem {
        b.warning("media-problem", problem.to_owned());
    }
    if view.reading {
        b.quiet("media-reading", medw::READING);
    }
    b.heading("media-held", medw::HELD, None)
        .line_list("media-held-lines", view.held);
    b.heading("media-models", medw::MODELS, None);
    if view.rows.is_empty() {
        if !view.reading {
            b.quiet("media-no-models", medw::NO_MODELS);
        }
    } else {
        let toned = |(text, tone): (&str, flinttrade_view::system::Tone)| {
            Cell::toned(text, state_tone(tone))
        };
        b.table(
            "media-model-rows",
            Table {
                columns: vec![
                    column("", 280.0, true),
                    column("", 130.0, false),
                    column("", 110.0, false),
                    column("", 160.0, false),
                ],
                rows: view
                    .rows
                    .iter()
                    .map(|row| {
                        vec![
                            Cell::toned(row.model.clone(), Tone::Plain),
                            Cell::toned(row.engine.clone(), Tone::Muted),
                            toned(row.state),
                            if row.can_load {
                                Cell::press(medw::LOAD, format!("{}{}", press::MEDIA_LOAD, row.key))
                            } else {
                                Cell::toned("", Tone::Muted)
                            },
                        ]
                    })
                    .collect(),
            },
        );
    }
    if view.loading {
        b.quiet("media-loading", medw::LOADING);
    }
    b.field(
        press::MEDIA_FILE,
        Field {
            label: Some(medw::FILE_BOX.to_owned()),
            hint: medw::FILE_HINT.to_owned(),
            value: Some(view.recording.to_owned()),
            submit: Some(press::MEDIA_TRANSCRIBE.to_owned()),
            width: Some(420.0),
            ..Field::default()
        },
    )
    .controls(
        "media-transcribe-actions",
        vec![button(
            press::MEDIA_TRANSCRIBE,
            medw::TRANSCRIBE,
            Look::Primary,
            !view.buttons.transcribe || view.recording.trim().is_empty(),
        )],
    )
    .quiet("media-transcribe-detail", medw::TRANSCRIBE_DETAIL);
    if !view.buttons.transcribe && !view.rows.iter().any(|r| r.state.0 == medw::LOADED) {
        b.quiet("media-need-model", medw::NEED_MODEL);
    }
    if view.transcribing {
        b.quiet("media-transcribing", medw::TRANSCRIBING);
    }
    if let Some((text, heard)) = &view.heard {
        b.heading("media-text", medw::TEXT, Some(heard.clone()));
        if text.is_empty() {
            b.quiet("media-no-text", medw::NO_TEXT);
        } else {
            b.text("media-text-body", text.clone(), Tone::Plain);
        }
    }
}

/// What the Decision model tab says beside the list.
struct DecisionNotes<'a> {
    refresh: bool,
    busy: Activity,
    problem: Option<String>,
    /// The box for the folder of its files, and the folder saved; `None`
    /// where the files can't be checked.
    folder: Option<(&'a FolderBox, &'a str)>,
}

/// The box for the folder of the decision model's files.
#[derive(Default)]
struct FolderBox {
    typed: String,
    /// Moves when the box should take [`Self::typed`] again.
    reset: u64,
    /// What is wrong with it.
    problem: Option<String>,
    /// The window for choosing one is open.
    picking: Option<Task<()>>,
}

/// The box for the folder of the model's files, and what reads them.
fn files_box(b: &mut Builder, folder: &FolderBox, saved: &str) {
    let typed = folder.typed.trim();
    let check = if typed == saved && !saved.is_empty() {
        dw::CHECK_AGAIN
    } else {
        dw::CHECK
    };
    b.field(
        press::DECISION_FOLDER,
        Field {
            label: Some(dw::FOLDER.to_owned()),
            value: Some(folder.typed.clone()),
            error: folder.problem.clone(),
            submit: Some(press::DECISION_CHECK.to_owned()),
            reset: folder.reset,
            width: Some(560.0),
            ..Field::default()
        },
    )
    .controls(
        "decision-files",
        vec![
            button(
                press::DECISION_CHECK,
                check,
                Look::Primary,
                typed.is_empty(),
            ),
            button(
                press::DECISION_PICK,
                dw::PICK_FOLDER,
                Look::Outline,
                folder.picking.is_some(),
            ),
        ],
    )
    .quiet(
        "decision-folder-means",
        dw::folder_means(PINNED_LAYA_FOLDER),
    );
}

/// The Decision model tab: what the model in use means, the list with Use
/// this model on each model that may be chosen now, and why a change was
/// refused.
fn decision_models(
    b: &mut Builder,
    rows: &[PickerRow],
    lines: &[flinttrade_view::system::Line],
    notes: &DecisionNotes<'_>,
) {
    b.quiet("decision-about", dw::ABOUT)
        .quiet("decision-closing", dw::CLOSING_NOTE)
        .line_list("decision-lines", lines);
    if let Some(problem) = &notes.problem {
        b.warning("decision-problem", problem.clone());
    }
    if let Some((folder, saved)) = notes.folder {
        files_box(b, folder, saved);
    }
    b.heading("decision-models", dw::MODELS, None).controls(
        "decision-refresh",
        vec![button(
            press::DECISION_REFRESH,
            dw::REFRESH,
            Look::Outline,
            !notes.refresh || notes.busy != Activity::Idle,
        )],
    );
    match notes.busy {
        Activity::Reading => {
            b.quiet("decision-busy", dw::READING);
        }
        Activity::Switching => {
            b.quiet("decision-busy", dw::SWITCHING);
        }
        Activity::Idle => {}
    }
    if rows.is_empty() {
        b.quiet(
            "decision-none",
            if notes.refresh {
                dw::NO_MODELS
            } else {
                dw::NOT_READ
            },
        );
        return;
    }
    let toned =
        |(text, tone): (&str, flinttrade_view::system::Tone)| Cell::toned(text, state_tone(tone));
    b.table(
        "decision-rows",
        Table {
            columns: vec![
                column(dw::HEADINGS[0], 210.0, true),
                column(dw::HEADINGS[1], 80.0, false),
                column(dw::HEADINGS[2], 120.0, false),
                column(dw::HEADINGS[3], 130.0, false),
                column(dw::HEADINGS[4], 210.0, false),
                column(dw::HEADINGS[5], 160.0, false),
                column("", 120.0, false),
            ],
            rows: rows
                .iter()
                .map(|row| {
                    vec![
                        noted(row.title.clone(), row.detail.clone(), Tone::Plain),
                        Cell::toned(row.size.clone(), Tone::Muted),
                        toned(row.fit),
                        toned(row.device),
                        Cell::toned(row.licence.0.clone(), state_tone(row.licence.1)),
                        toned(row.state),
                        if row.can_use {
                            Cell::press(dw::USE, format!("{}{}", press::DECISION_USE, row.name))
                        } else {
                            Cell::toned(if row.chosen { dw::IN_USE } else { dw::USE }, Tone::Muted)
                        },
                    ]
                })
                .collect(),
        },
    );
}

impl ScreenPanel for StudioView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let conversation = self.desk.read(cx).assistant.clone();
        match action {
            Action::Field { id, text } if id == press::ADDRESS => self.address = text,
            Action::Field { id, text } if id == press::MODELS_REPO => self.repo = text,
            Action::Field { id, text } if id == press::DOCS_QUERY => self.query = text,
            Action::Field { id, text } if id == press::MEDIA_FILE => self.recording = text,
            Action::Field { id, text } if id == press::DECISION_FOLDER => {
                self.folder.typed = text;
                self.folder.problem = None;
                cx.notify();
            }
            Action::Field { id, text } if id == press::KEY => {
                // The old text is wiped as its holder is dropped.
                self.key = Zeroizing::new(text);
            }
            Action::Field { id, text } => {
                if self.train.typed(&id, text) {
                    // Start's rules follow the form.
                    cx.notify();
                }
            }
            Action::Send { text } => {
                if conversation.update(cx, |c, cx| c.send(&text, cx)) {
                    self.cleared += 1;
                    cx.notify();
                }
            }
            Action::Stop => conversation.update(cx, |c, cx| c.stop(cx)),
            Action::NewChat => conversation.update(cx, |c, cx| c.new_chat(cx)),
            Action::Press { id } => self.press(&id, cx),
            _ => {}
        }
    }
}

impl StudioView {
    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let conversation = self.desk.read(cx).assistant.clone();
        let training = self.train.training.clone();
        if let Some(i) = id.strip_prefix(press::TAB) {
            if let Some(&t) = i.parse::<usize>().ok().and_then(|i| Tab::ALL.get(i)) {
                self.show_tab(t, cx);
            }
        } else if let Some(model) = id.strip_prefix(press::CHOOSE) {
            conversation.update(cx, |c, cx| c.choose(model, cx));
        } else if let Some(model) = id.strip_prefix(press::LOAD) {
            conversation.update(cx, |c, cx| c.load(model, cx));
        } else if let Some(model) = id.strip_prefix(press::UNLOAD) {
            conversation.update(cx, |c, cx| c.unload(model, cx));
        } else if let Some(quant) = id.strip_prefix(press::MODELS_DOWNLOAD) {
            let models = self.desk.read(cx).models.clone();
            models.update(cx, |m, cx| m.download(quant, cx));
        } else if let Some(quant) = id.strip_prefix(press::MODELS_LOAD) {
            let models = self.desk.read(cx).models.clone();
            models.update(cx, |m, cx| m.load(quant, cx));
        } else if let Some(kb) = id.strip_prefix(press::DOCS_CHOOSE) {
            let documents = self.desk.read(cx).documents.clone();
            documents.update(cx, |d, cx| d.choose(kb, cx));
        } else if let Some(key) = id.strip_prefix(press::MEDIA_LOAD) {
            let media = self.desk.read(cx).media.clone();
            media.update(cx, |m, cx| m.load(key, cx));
        } else if let Some(model) = id.strip_prefix(press::DECISION_USE) {
            let models = self.desk.read(cx).decision_models.clone();
            models.update(cx, |m, cx| m.use_model(model, cx));
        } else if let Some(dataset) = id.strip_prefix(train_view::press::USE_DATASET) {
            let edit = flinttrade_view::training::buttons(&training.read(cx).status()).edit;
            if edit {
                let datasets = training.read(cx).datasets().to_vec();
                self.train.use_dataset(dataset, &datasets);
                cx.notify();
            }
        } else if let Some(dataset) = id.strip_prefix(train_view::press::DELETE_DATASET) {
            let dataset = dataset.to_owned();
            training.update(cx, |t, cx| t.delete_dataset(&dataset, cx));
        } else if let Some(run) = id.strip_prefix(train_view::press::RESUME) {
            let run = run.to_owned();
            training.update(cx, |t, cx| t.resume(&run, cx));
        } else if let Some(run) = id.strip_prefix(train_view::press::EXPORT) {
            let run = run.to_owned();
            training.update(cx, |t, cx| t.export_gguf(&run, cx));
        } else if let Some(run) = id.strip_prefix(train_view::press::DELETE_RUN) {
            let run = run.to_owned();
            training.update(cx, |t, cx| t.delete_run(&run, cx));
        } else if let Some(i) = id.strip_prefix(train_view::press::METHOD) {
            let edit = flinttrade_view::training::buttons(&training.read(cx).status()).edit;
            if let Some(&m) = i.parse::<usize>().ok().and_then(|i| Method::ALL.get(i))
                && edit
            {
                self.train.set_method(m);
                cx.notify();
            }
        } else {
            let status = training.read(cx).status();
            let live = flinttrade_view::training::buttons(&status);
            match id {
                press::CONNECT => self.connect(cx),
                press::DISCONNECT => self.studio(cx).update(cx, |s, cx| s.disconnect(cx)),
                press::OPEN => self.open_in_browser(cx),
                press::READ_AGAIN => self.studio(cx).update(cx, |s, cx| s.read_again(cx)),
                press::MODELS_REFRESH => conversation.update(cx, |c, cx| c.refresh(cx)),
                press::MODELS_SHOW => {
                    let models = self.desk.read(cx).models.clone();
                    let repo = self.repo.clone();
                    models.update(cx, |m, cx| m.show(&repo, cx));
                }
                press::SHELF_REFRESH => {
                    let models = self.desk.read(cx).models.clone();
                    models.update(cx, |m, cx| m.refresh(cx));
                }
                press::MODELS_CANCEL => {
                    let models = self.desk.read(cx).models.clone();
                    models.update(cx, |m, cx| m.cancel(cx));
                }
                press::MODELS_UPDATE => {
                    let models = self.desk.read(cx).models.clone();
                    models.update(cx, |m, cx| m.update_llama(cx));
                }
                press::DOCS_REFRESH => {
                    let documents = self.desk.read(cx).documents.clone();
                    documents.update(cx, |d, cx| d.refresh(cx));
                }
                press::DOCS_SEARCH => {
                    let documents = self.desk.read(cx).documents.clone();
                    let query = self.query.clone();
                    documents.update(cx, |d, cx| d.search(&query, cx));
                }
                press::MEDIA_REFRESH => {
                    let media = self.desk.read(cx).media.clone();
                    media.update(cx, |m, cx| m.refresh(cx));
                }
                press::MEDIA_TRANSCRIBE => {
                    let media = self.desk.read(cx).media.clone();
                    let recording = self.recording.clone();
                    media.update(cx, |m, cx| m.transcribe(&recording, cx));
                }
                press::DECISION_REFRESH => {
                    let models = self.desk.read(cx).decision_models.clone();
                    models.update(cx, |m, cx| m.refresh(cx));
                }
                press::DECISION_CHECK => self.check_files(cx),
                press::DECISION_PICK => self.pick_folder(cx),
                train_view::press::DECISION if live.edit => {
                    self.train.set_decision(!self.train.decision);
                    cx.notify();
                }
                train_view::press::START if live.start => {
                    let form = self.train.form();
                    training.update(cx, |t, cx| t.start(&form, cx));
                }
                train_view::press::STOP if live.stop => training.update(cx, |t, cx| t.stop(cx)),
                train_view::press::REFRESH if live.refresh => {
                    training.update(cx, |t, cx| t.refresh(cx));
                }
                train_view::press::USE_FILE if live.edit => {
                    self.train.stored = None;
                    cx.notify();
                }
                train_view::press::CANCEL_EXPORT => {
                    training.update(cx, |t, cx| t.cancel_export(cx));
                }
                _ => {}
            }
        }
    }
}

impl Focusable for StudioView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for StudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("studio")
            .key_context(STUDIO_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseStudio, window, _| window.remove_window())
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part as Block;
    use flinttrade_view::studio::Connection;

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn connection_page(status: &StudioStatus) -> Page {
        let mut b = Builder::window();
        connection(&mut b, status, true, "http://127.0.0.1:8888", 0, 3);
        b.finish()
    }

    #[::core::prelude::v1::test]
    fn the_window_has_the_connection_assistant_and_train_tabs() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(
            names,
            [
                w::CONNECTION_TAB,
                aw::TAB,
                mw::TAB,
                tw::TAB,
                dw::TAB,
                docw::TAB,
                medw::TAB
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn the_key_box_is_masked_and_never_sent_a_key() {
        let page = connection_page(&StudioStatus::default());
        let Some(Block::Field { field }) = find(&page, press::KEY) else {
            panic!("the key box");
        };
        assert!(field.masked);
        assert_eq!(field.value, None);
        assert_eq!(field.reset, 3);
        assert_eq!(field.submit.as_deref(), Some(press::CONNECT));
        let Some(Block::Field { field }) = find(&page, press::ADDRESS) else {
            panic!("the address box");
        };
        assert!(!field.masked);
        assert_eq!(field.value.as_deref(), Some("http://127.0.0.1:8888"));
    }

    #[::core::prelude::v1::test]
    fn disconnect_and_the_browser_wait_for_a_connection() {
        let page = connection_page(&StudioStatus {
            connection: Connection::NotConnected,
            ..StudioStatus::default()
        });
        let Some(Block::Controls { controls }) = find(&page, "actions") else {
            panic!("the buttons");
        };
        assert_eq!(
            controls[1],
            button(press::DISCONNECT, w::DISCONNECT, Look::Outline, true)
        );
        assert_eq!(
            controls[2],
            button(press::READ_AGAIN, w::REFRESH, Look::Outline, true)
        );
        assert_eq!(
            controls[3],
            button(press::OPEN, w::OPEN, Look::Outline, true)
        );
    }

    #[::core::prelude::v1::test]
    fn read_again_is_live_while_connected_and_not_already_reading() {
        let connected = StudioStatus {
            connection: Connection::Connected,
            ..StudioStatus::default()
        };
        let page = connection_page(&connected);
        let Some(Block::Controls { controls }) = find(&page, "actions") else {
            panic!("the buttons");
        };
        assert_eq!(
            controls[2],
            button(press::READ_AGAIN, w::REFRESH, Look::Outline, false)
        );
        let mut b = Builder::window();
        connection(&mut b, &connected, false, "http://127.0.0.1:8888", 0, 3);
        let page = b.finish();
        let Some(Block::Controls { controls }) = find(&page, "actions") else {
            panic!("the buttons");
        };
        assert_eq!(
            controls[2],
            button(press::READ_AGAIN, w::REFRESH, Look::Outline, true)
        );
    }

    #[::core::prelude::v1::test]
    fn a_model_offers_only_the_acts_that_are_live() {
        let row = ModelRow {
            id: "qwen".to_owned(),
            state: "Loaded",
            detail: None,
            tone: flinttrade_view::system::Tone::Good,
            chosen: false,
            can_choose: true,
            can_load: false,
            can_unload: true,
        };
        let mut b = Builder::window();
        models(&mut b, &[row], true);
        let page = b.finish();
        let Some(Block::Table { table }) = find(&page, "model-rows") else {
            panic!("the models");
        };
        assert_eq!(
            table.rows[0][2].press.as_deref(),
            Some("assistant-choose:qwen")
        );
        assert_eq!(table.rows[0][3].press, None);
        assert_eq!(
            table.rows[0][4].press.as_deref(),
            Some("assistant-unload:qwen")
        );
    }

    #[::core::prelude::v1::test]
    fn the_decision_tab_shows_licences_and_offers_use_only_when_live() {
        use flinttrade_view::decision_model::{PickerModel, PickerState};
        let models = vec![
            PickerModel {
                name: "laya-english".to_owned(),
                download_bytes: Some(846_000_000),
                available: true,
                ..PickerModel::default()
            },
            PickerModel {
                name: "openjev".to_owned(),
                download_bytes: Some(28_000_000_000),
                available: true,
                ..PickerModel::default()
            },
        ];
        let state = PickerState {
            connected: true,
            enabled: true,
            configured: Some("laya-english".to_owned()),
            loaded: Some("laya-english".to_owned()),
            gpu_available: true,
            ..PickerState::default()
        };
        let mut b = Builder::window();
        decision_models(
            &mut b,
            &picker::picker_rows(&models, &state),
            &picker::picker_lines(&models, &state),
            &DecisionNotes {
                refresh: true,
                busy: Activity::Idle,
                problem: Some(dw::SWITCH_MARKET_HOURS.to_owned()),
                folder: None,
            },
        );
        let page = b.finish();
        let Some(Block::Table { table }) = find(&page, "decision-rows") else {
            panic!("the models");
        };
        // The model in use has no Use button; the other one has.
        assert_eq!(table.rows[0][6].press, None);
        assert_eq!(
            table.rows[1][6].press.as_deref(),
            Some("decision-use:openjev")
        );
        assert!(table.rows[1][4].text.contains("CC BY-NC 4.0"));
        assert!(find(&page, "decision-problem").is_some());
    }

    #[::core::prelude::v1::test]
    fn the_models_tab_offers_download_cancel_and_load_only_when_live() {
        use flinttrade_view::models::{Fit, Job, QuantInfo, ShelfState};
        let quants = vec![
            QuantInfo {
                quant: "Q4_K_M".to_owned(),
                size_bytes: 2_497_281_120,
                downloaded: true,
                fit: Fit::Fits,
                ..QuantInfo::default()
            },
            QuantInfo {
                quant: "Q8_0".to_owned(),
                size_bytes: 4_280_405_600,
                fit: Fit::PartlyOnProcessor,
                ..QuantInfo::default()
            },
        ];
        let state = ShelfState {
            connected: true,
            repo: Some("unsloth/Qwen3-4B-Instruct-2507-GGUF".to_owned()),
            free_gpu_gb: Some(7.1),
            update_locked: true,
            ..ShelfState::default()
        };
        let draw = |state: &ShelfState| {
            let mut b = Builder::window();
            models_tab(
                &mut b,
                &ModelsView {
                    repo: "unsloth/Qwen3-4B-Instruct-2507-GGUF",
                    rows: &shelf::quant_rows(&quants, state),
                    lines: &shelf::shelf_lines(state),
                    buttons: shelf::shelf_buttons(state),
                    shown: true,
                    reading: false,
                    problem: None,
                },
            );
            b.finish()
        };
        let page = draw(&state);
        let Some(Block::Table { table }) = find(&page, "models-rows") else {
            panic!("the quantisations");
        };
        assert_eq!(table.rows[0][4].press, None);
        assert_eq!(
            table.rows[0][6].press.as_deref(),
            Some("models-load:Q4_K_M")
        );
        assert_eq!(
            table.rows[1][4].press.as_deref(),
            Some("models-download:Q8_0")
        );
        assert!(table.rows.iter().all(|row| row[5].press.is_none()));
        let downloading = ShelfState {
            job: Job::Downloading {
                quant: "Q8_0".to_owned(),
                fraction: Some(0.5),
                total_bytes: 4_280_405_600,
            },
            ..state
        };
        let page = draw(&downloading);
        let Some(Block::Table { table }) = find(&page, "models-rows") else {
            panic!("the quantisations");
        };
        assert_eq!(table.rows[1][5].press.as_deref(), Some("models-cancel"));
        assert_eq!(table.rows[0][6].press, None);
        let Some(Block::Controls { controls }) = find(&page, "models-actions") else {
            panic!("the buttons");
        };
        // No llama.cpp update in market hours.
        assert_eq!(
            controls[2],
            button(press::MODELS_UPDATE, mw::UPDATE_LLAMA, Look::Outline, true)
        );
    }

    #[::core::prelude::v1::test]
    fn the_folder_box_offers_another_look_at_the_same_folder() {
        let folder = FolderBox {
            typed: "/models/laya".to_owned(),
            ..FolderBox::default()
        };
        let label = |folder: &FolderBox, saved: &str| {
            let mut b = Builder::window();
            files_box(&mut b, folder, saved);
            let page = b.finish();
            assert!(find(&page, press::DECISION_FOLDER).is_some());
            let Some(Block::Controls { controls }) = find(&page, "decision-files") else {
                panic!("the buttons");
            };
            format!("{:?}", controls[0])
        };
        assert!(label(&folder, "/models/laya").contains(dw::CHECK_AGAIN));
        assert!(!label(&folder, "").contains(dw::CHECK_AGAIN));
    }

    #[::core::prelude::v1::test]
    fn the_studio_code_reaches_no_engine_route() {
        // The Studio window and runner talk to Studio only: never the
        // engine's client, so they cannot place an order.
        for source in [
            include_str!("studio_window.rs"),
            include_str!("studio/mod.rs"),
            include_str!("../../core/src/studio/mod.rs"),
            include_str!("../../core/src/studio/net.rs"),
            include_str!("../../core/src/studio/stream.rs"),
            include_str!("studio/chat.rs"),
            include_str!("studio/train.rs"),
            include_str!("studio/decision.rs"),
            include_str!("studio/models.rs"),
            include_str!("train_view.rs"),
            include_str!("panels/assistant.rs"),
        ] {
            assert!(!source.contains(concat!("engine::", "client")));
            assert!(!source.contains(concat!("Engine", "Link")));
            assert!(!source.contains(concat!("0.0.0", ".0")));
        }
    }
}
