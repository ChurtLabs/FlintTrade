//! Learn, Your documents: the person's own notes and rules, searched with
//! the lessons on this computer, and an answer from what was found when they
//! ask their AI for one.

use std::io::Read as _;
use std::path::Path;

use flinttrade_desk_core::{
    helper::{self, DocumentAct},
    upkeep::sentence,
};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Field, Look},
};
use flinttrade_view::{
    en_in,
    helper::{self as asked, AiDocuments, AiPassage, LONGEST_DOCUMENT},
    system::engine_time,
    words::{data, helper as w, upkeep},
};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        Reader,
        client::{Client, LinkError, Local, Session},
    },
    helper_ask::HelperAsk,
    page::{Builder, button, column},
    settings_panel::Section,
};

/// What its boxes and buttons post.
mod press {
    pub const QUESTION: &str = "documents:question";
    pub const SEARCH: &str = "documents:search";
    pub const ASK: &str = "documents:ask";
    pub const ADD: &str = "documents:add";
    pub const REMOVE: &str = "documents:remove:";
    pub const SYSTEM: &str = "documents:system";
}

/// What was found, and for which question.
struct Found {
    question: String,
    passages: Vec<AiPassage>,
}

/// The page's state.
pub struct Documents {
    desk: Entity<Desk>,
    ask: Entity<HelperAsk>,
    /// The link's generation the list was read with.
    read_with: Option<u64>,
    list: Option<AiDocuments>,
    question: String,
    found: Option<Found>,
    said: Option<(String, Tone)>,
    /// One ask of the engine at a time.
    work: Option<Task<()>>,
    picking: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// The text of the file at `path` and its name, or why not.
fn read(path: &Path) -> Result<(String, String), &'static str> {
    let name = path.file_name().and_then(|name| name.to_str());
    let name = name.filter(|name| asked::readable(name));
    let name = name.ok_or(w::WRONG_KIND)?.to_owned();
    let file = std::fs::File::open(path).map_err(|_| w::NOT_TEXT)?;
    let mut text = String::new();
    // One byte more than fits says that it doesn't.
    file.take(LONGEST_DOCUMENT as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| w::NOT_TEXT)?;
    if text.len() > LONGEST_DOCUMENT {
        return Err(w::TOO_LONG);
    }
    let text = text.trim_start_matches('\u{feff}').to_owned();
    if text.trim().is_empty() {
        return Err(w::NOT_TEXT);
    }
    Ok((name, text))
}

impl Documents {
    pub fn new(desk: Entity<Desk>, cx: &mut Context<'_, Self>) -> Self {
        let ask = cx.new(|_| HelperAsk::new(desk.clone()));
        let engine = desk.read(cx).engine.clone();
        let subs = vec![
            cx.observe(&ask, |_, _, cx| cx.notify()),
            cx.observe(&engine, |this, _, cx| this.follow(cx)),
        ];
        Self {
            desk,
            ask,
            read_with: None,
            list: None,
            question: String::new(),
            found: None,
            said: None,
            work: None,
            picking: None,
            _subs: subs,
        }
    }

    fn reader(&self, cx: &App) -> Option<Reader> {
        self.desk.read(cx).engine.read(cx).reader()
    }

    /// The session changed: with none, nothing read stays.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.reader(cx).map(|reader| reader.generation);
        if self.read_with.is_some() && now != self.read_with {
            self.read_with = None;
            self.list = None;
            self.found = None;
            self.said = None;
            self.work = None;
            self.ask.update(cx, HelperAsk::clear);
            if now.is_some() {
                self.show(cx);
            }
        }
        cx.notify();
    }

    /// Reads the list once the page is shown.
    pub fn show(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.reader(cx).map(|reader| reader.generation);
        if now.is_some() && now != self.read_with {
            self.read_with = now;
            self.change(DocumentAct::Read, None, cx);
        }
    }

    /// Asks the engine; what it told goes to `then`.
    fn engine<T: Send + 'static>(
        &mut self,
        how: impl FnOnce(&Client, &Session) -> Result<Local<T>, LinkError> + Send + 'static,
        then: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.desk.read(cx).engine.clone();
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        self.said = None;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { how(&reader.client, &reader.session) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                match result {
                    Ok(Local::Told(told)) => then(this, told),
                    Ok(Local::Refused { why, .. }) => {
                        this.said = Some((sentence(&why), Tone::Bad));
                    }
                    Ok(Local::NotThere) => {
                        this.said = Some((w::NOT_THERE.to_owned(), Tone::Bad));
                    }
                    Err(error) => {
                        this.said = Some((w::NO_ANSWER.to_owned(), Tone::Bad));
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn change(&mut self, act: DocumentAct, done: Option<String>, cx: &mut Context<'_, Self>) {
        self.engine(
            move |client, session| helper::documents(client, session, &act),
            move |this, list| {
                this.list = Some(list);
                this.said = done.map(|words| (words, Tone::Good));
            },
            cx,
        );
    }

    fn search(&mut self, cx: &mut Context<'_, Self>) {
        let question = self.question.trim().to_owned();
        if question.is_empty() {
            return;
        }
        self.ask.update(cx, HelperAsk::clear);
        self.found = None;
        let asked = question.clone();
        self.engine(
            move |client, session| helper::search(client, session, &asked),
            move |this, passages| this.found = Some(Found { question, passages }),
            cx,
        );
    }

    fn pick(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(w::ADD.into()),
        });
        self.picking = Some(cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                // Closed without picking one.
                Ok(Ok(None)) => return,
                Ok(Err(_)) | Err(_) => None,
            };
            let text = match path {
                Some(path) => {
                    let job = cx.background_executor().spawn(async move { read(&path) });
                    job.await
                }
                None => Err(w::NO_PICKER),
            };
            let _ = this.update(cx, |this, cx| {
                // What was found is out of date, and would push the message
                // about the file off the page.
                this.found = None;
                this.ask.update(cx, HelperAsk::clear);
                match text {
                    Ok((name, text)) => {
                        let done = w::document_added(&name);
                        this.change(DocumentAct::Add { name, text }, Some(done), cx);
                    }
                    Err(why) => this.said = Some((why.to_owned(), Tone::Bad)),
                }
                cx.notify();
            });
        }));
    }

    /// A box changed.
    pub fn typed(&mut self, id: &str, text: String) {
        if id == press::QUESTION {
            self.question = text;
        }
    }

    /// Takes a press; `false` when it is not one of its own.
    pub fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) -> bool {
        if self.ask.update(cx, |ask, cx| ask.press(id, cx)) {
            return true;
        }
        let busy = self.work.is_some();
        match id {
            press::SEARCH if !busy => self.search(cx),
            press::ADD if !busy => self.pick(cx),
            press::ASK => {
                if let Some(found) = self.found.as_ref().filter(|one| !one.passages.is_empty()) {
                    let (question, passages) = (found.question.clone(), found.passages.clone());
                    self.ask.update(cx, |ask, cx| {
                        ask.look(
                            move |notes| Some(asked::from_passages(&question, &passages, notes)),
                            cx,
                        );
                    });
                }
            }
            press::SYSTEM => {
                let desk = self.desk.clone();
                cx.defer(move |cx| {
                    desk.update(cx, |d, cx| d.open_settings_at(Section::System, cx));
                });
            }
            id => match id.strip_prefix(press::REMOVE) {
                Some(id) if !busy => {
                    // It may be among what was found.
                    self.found = None;
                    self.ask.update(cx, HelperAsk::clear);
                    let act = DocumentAct::Remove(id.to_owned());
                    self.change(act, Some(w::DOCUMENT_REMOVED.to_owned()), cx);
                }
                _ => return id.starts_with("documents:"),
            },
        }
        cx.notify();
        true
    }

    /// The page.
    pub fn page(&self, b: &mut Builder, cx: &App) {
        b.place("documents").title("title", w::DOCUMENTS);
        if self.reader(cx).is_none() {
            b.empty(
                "documents-signed-out",
                upkeep::NEEDS_ENGINE,
                upkeep::NEEDS_ENGINE_DETAIL,
            )
            .controls(
                "documents-system",
                vec![button(
                    press::SYSTEM,
                    data::OPEN_SYSTEM,
                    Look::Primary,
                    false,
                )],
            );
            return;
        }
        let busy = self.work.is_some();
        b.quiet("documents-about", w::DOCUMENTS_ABOUT)
            .field(
                press::QUESTION,
                Field {
                    hint: w::SEARCH_BOX.to_owned(),
                    value: Some(self.question.clone()),
                    submit: Some(press::SEARCH.to_owned()),
                    width: Some(520.0),
                    ..Field::default()
                },
            )
            .controls(
                "documents-search",
                vec![button(press::SEARCH, w::SEARCH, Look::Primary, busy)],
            );
        if let Some((words, tone)) = &self.said {
            b.small("documents-said", words.clone(), *tone);
        }
        if let Some(found) = &self.found {
            self.results(b, found, self.ask.read(cx));
        }
        self.added(b, busy);
    }

    fn results(&self, b: &mut Builder, found: &Found, ask: &HelperAsk) {
        if found.passages.is_empty() {
            b.quiet("documents-none", w::NOTHING_FOUND);
            return;
        }
        if let Some(told) = ask.told() {
            b.heading("answer-heading", w::ANSWER, None);
            let said = asked::answer_from(&told.text, &found.passages);
            match said.map(|said| (said.answer, said.from)) {
                None => {
                    b.warning("answer", w::NOT_READ);
                }
                Some((None, _)) => {
                    b.text("answer", w::NOT_IN_THEM, Tone::Plain);
                }
                Some((Some(answer), from)) => {
                    b.text("answer", answer, Tone::Plain);
                    if !from.is_empty() {
                        b.quiet("answer-from", w::taken_from(&from));
                    }
                }
            }
            b.quiet("answer-by", w::answered_by(&told.model));
        }
        ask.blocks(b);
        if ask.open() {
            return;
        }
        b.controls(
            "documents-ask",
            vec![button(press::ASK, w::ASK, Look::Outline, false)],
        )
        .heading("found-heading", w::FOUND, None);
        for (i, passage) in found.passages.iter().enumerate() {
            let kind = if passage.lesson {
                w::FROM_LESSON
            } else {
                w::FROM_DOCUMENT
            };
            b.heading(
                &format!("found-{i}-name"),
                &passage.name,
                Some(kind.to_owned()),
            )
            .text(
                &format!("found-{i}"),
                asked::shown(&passage.text),
                Tone::Muted,
            );
        }
    }

    /// The documents, and the way to add one.
    fn added(&self, b: &mut Builder, busy: bool) {
        let Some(list) = &self.list else {
            return;
        };
        b.heading("added-heading", w::ADDED, None);
        if list.documents.is_empty() {
            b.quiet("added-none", w::NO_DOCUMENTS);
        } else {
            let rows = list.documents.iter().map(|one| {
                let added = engine_time(&one.added).map(|at| en_in::date(at.date()));
                let count = i64::try_from(one.characters).unwrap_or(i64::MAX);
                vec![
                    Cell::plain(one.name.clone()),
                    Cell::toned(en_in::quantity(count), Tone::Muted),
                    Cell::toned(added.unwrap_or_default(), Tone::Muted),
                    Cell::press(w::REMOVE, format!("{}{}", press::REMOVE, one.id)),
                ]
            });
            let rows = rows.collect();
            let mut size = column(w::SIZE, 110.0, false);
            size.numbers = true;
            b.table(
                "added",
                Table {
                    columns: vec![
                        column(w::NAME, 300.0, true),
                        size,
                        column(w::MEMORY_ADDED, 110.0, false),
                        column("", 90.0, false),
                    ],
                    rows,
                },
            );
        }
        b.controls(
            "added-add",
            vec![button(press::ADD, w::ADD, Look::Outline, busy)],
        )
        .quiet("added-detail", w::ADD_DETAIL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn only_a_text_file_that_fits_is_read() {
        let folder =
            std::env::temp_dir().join(format!("flinttrade-desk-documents-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let file = |name: &str, bytes: &[u8]| {
            let path = folder.join(name);
            std::fs::write(&path, bytes).expect("file");
            read(&path)
        };
        assert_eq!(
            file("rules.md", "\u{feff}Stop after two.".as_bytes()),
            Ok(("rules.md".to_owned(), "Stop after two.".to_owned()))
        );
        assert_eq!(file("rules.pdf", b"%PDF"), Err(w::WRONG_KIND));
        assert_eq!(file("a.txt", &[0xff, 0xfe, 0]), Err(w::NOT_TEXT));
        assert_eq!(file("b.txt", b" \n"), Err(w::NOT_TEXT));
        let long = vec![b'x'; LONGEST_DOCUMENT + 1];
        assert_eq!(file("c.txt", &long), Err(w::TOO_LONG));
        std::fs::remove_dir_all(&folder).expect("clean");
    }
}
