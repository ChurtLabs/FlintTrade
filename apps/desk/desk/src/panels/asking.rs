//! Reading from the engine on a timer, for a widget that shows several
//! answers: each is asked for when the page needs it, stands for a while,
//! and is asked for again sooner when it did not come. A hidden widget does
//! not read, and a new sign-in forgets what was read.

use std::{
    collections::HashMap,
    hash::Hash,
    time::{Duration, Instant},
};

use gpui_kit::*;

use crate::{
    engine::{
        EngineLink, Reader,
        client::{CompanyRead, LinkError},
    },
    screen_host::{OnShow, ScreenPanel},
};

/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often a widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);

/// What is asked for, and when it was.
pub struct Asking<A> {
    engine: Entity<EngineLink>,
    generation: Option<u64>,
    /// When each was asked for, and whether it came.
    asked: HashMap<A, (Instant, bool)>,
    reading: HashMap<A, Task<()>>,
    on_show: OnShow,
    _beat: Task<()>,
    _engine: Subscription,
}

/// A widget that reads so.
pub trait Asks: ScreenPanel + Sized {
    /// One read.
    type Ask: Clone + Eq + Hash + Send + 'static;
    /// What came of it.
    type Answer: Send + 'static;

    /// Its [`Asking`].
    fn asking(&mut self) -> &mut Asking<Self::Ask>;
    /// What the page shown needs.
    fn needs(&self, cx: &App) -> Vec<Self::Ask>;
    /// How long an answer stands.
    fn lasts(ask: &Self::Ask) -> Duration;
    /// Asks the engine, off the main thread.
    fn read(reader: &Reader, ask: Self::Ask) -> Result<Self::Answer, LinkError>;
    /// Keeps the answer, or `None` when none came; whether it says something
    /// that lasts.
    fn take(&mut self, ask: &Self::Ask, answer: Option<Self::Answer>) -> bool;
    /// Forgets everything read.
    fn forget(&mut self);
}

impl<A: Clone + Eq + Hash + Send + 'static> Asking<A> {
    /// Nothing asked yet.
    pub fn new<P: Asks<Ask = A>>(engine: &Entity<EngineLink>, cx: &mut Context<'_, P>) -> Self {
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    if this.asking().on_show.seen() {
                        ask(this, cx);
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        Self {
            engine: engine.clone(),
            generation: None,
            asked: HashMap::new(),
            reading: HashMap::new(),
            on_show: OnShow::default(),
            _beat: beat,
            _engine: cx.observe(engine, |this, _, cx| follow(this, cx)),
        }
    }

    /// Whether the shell shows the widget.
    pub fn on_show(&mut self) -> &mut OnShow {
        &mut self.on_show
    }

    /// Whether the desk is signed in to the engine.
    pub fn signed_in(&self, cx: &App) -> bool {
        self.engine.read(cx).reader().is_some()
    }
}

/// A new sign-in forgets what was read.
pub fn follow<P: Asks>(this: &mut P, cx: &mut Context<'_, P>) {
    let engine = this.asking().engine.clone();
    let now = engine.read(cx).reader().map(|r| r.generation);
    let asking = this.asking();
    if now != asking.generation {
        asking.generation = now;
        asking.asked.clear();
        asking.reading.clear();
        this.forget();
    }
    ask(this, cx);
    cx.notify();
}

/// Asks for what is needed and not read lately.
pub fn ask<P: Asks>(this: &mut P, cx: &mut Context<'_, P>) {
    let engine = this.asking().engine.clone();
    for what in this.needs(cx) {
        let asking = this.asking();
        let stands = asking
            .asked
            .get(&what)
            .is_some_and(|(at, came)| at.elapsed() < if *came { P::lasts(&what) } else { AGAIN });
        if stands || asking.reading.contains_key(&what) {
            continue;
        }
        let Some(reader) = engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let asked = what.clone();
        let job = cx
            .background_executor()
            .spawn(async move { P::read(&reader, asked) });
        let which = what.clone();
        let link = engine.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.asking().generation != Some(generation) {
                    return;
                }
                this.asking().reading.remove(&which);
                let answer = match result {
                    Ok(answer) => Some(answer),
                    Err(error) => {
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        None
                    }
                };
                let came = this.take(&which, answer);
                this.asking().asked.insert(which, (Instant::now(), came));
                // One answer can say what to ask for next.
                ask(this, cx);
                cx.notify();
            });
        });
        this.asking().reading.insert(what, task);
    }
}

/// Asks for what the page shows again, now.
pub fn again<P: Asks>(this: &mut P, cx: &mut Context<'_, P>) {
    for what in this.needs(cx) {
        this.asking().asked.remove(&what);
    }
    ask(this, cx);
    cx.notify();
}

/// Puts `read` in `held`, unless it only says "not now" and `held` has an
/// answer. Whether it says something that lasts.
pub fn keep<T>(held: &mut Option<CompanyRead<T>>, read: Option<CompanyRead<T>>) -> bool {
    let read = read.unwrap_or(CompanyRead::Later);
    let came = !matches!(read, CompanyRead::Later | CompanyRead::SignIn);
    if !matches!(read, CompanyRead::Later) || !matches!(held, Some(CompanyRead::Read(_))) {
        *held = Some(read);
    }
    came
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_read_that_did_not_come_leaves_the_one_before() {
        let mut held = None;
        assert!(!keep::<u8>(&mut held, None));
        assert_eq!(held, Some(CompanyRead::Later));
        assert!(keep(&mut held, Some(CompanyRead::Read(1))));
        assert!(!keep(&mut held, None));
        assert_eq!(held, Some(CompanyRead::Read(1)));
        // Signing out of the broker is worth saying.
        assert!(!keep(&mut held, Some(CompanyRead::SignIn)));
        assert_eq!(held, Some(CompanyRead::SignIn));
    }
}
