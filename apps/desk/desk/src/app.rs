//! The desk as one running app: what lives as long as the process, not as
//! long as a window.
//!
//! [`Desk`] holds the market (live Upstox prices for the chart and the
//! watchlists in Practice, see [`crate::live`]), the order journal, the link colours, the look, the PIN lock, the
//! settings, the sounds, the notice history and the tray. It also watches
//! the saved scans and says when a symbol starts to match one, once a
//! market is there to scan. The main window ([`Workspace`]) and the
//! Settings window ([`SettingsView`]) are views onto it, so closing the main
//! window to the tray keeps the desk and its engine session running, and
//! **Show desk** opens a new window on the same state, with the saved
//! layout.
//!
//! Closing the main window hides it to the tray when a tray icon is shown.
//! With `--no-tray`, or when no tray can be shown, closing asks to quit
//! instead. Quitting always asks first.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use flinttrade_view::{
    spoken::spoken,
    theme::DayResult,
    words::{
        automation, desk, evaluation, first_run, go_live as live_words, journal, kept_stops, learn,
        live_orders, position, strategies, studio, system, voice as spoken_words,
    },
};
use gpui_kit::component::dock::{PanelInfo, panel_handle, register_panel};
use gpui_kit::*;

use crate::{
    account_changes::ChangesRead,
    ai_orders::AiOrders,
    automation_notices::AutomationNews,
    automation_window::AutomationView,
    awake::Awake,
    basket::BasketStore,
    behind_lock::BehindLock,
    engine::{
        EngineLink,
        http::Address,
        launch::{self, OwnEngine},
    },
    evaluation_window::EvaluationView,
    first_run_window::FirstRunView,
    go_live_window::GoLiveView,
    gpu::GpuCheck,
    hidden_amounts,
    instrument::LinkBus,
    journal_window::JournalView,
    kept_stops_window::{KeptStops, KeptStopsView},
    layouts,
    learn_window::LearnView,
    live::LiveFeed,
    live_orders_window::{LiveOrders, LiveOrdersView},
    lock::{DeskLock, Guard, IDLE_CHECK},
    logbook,
    look::{self, Appearance},
    market::Market,
    notices::{self, History, NoticeLog, ScanWatch},
    options::Options,
    order_gate::{self, Account},
    panels::{
        SaveRequest, WidgetHandles, built_widget,
        chart::{self, ChartPanel},
        coming::{self, ComingPanel},
        scalper::{self, ScalperPanel},
    },
    pin,
    position_window::PositionView,
    practice::PracticeDesk,
    price_alerts::PriceAlerts,
    safety_notices::SafetyNotices,
    scan_view,
    settings::{self, Look, Prefs},
    settings_panel::Section,
    settings_window::SettingsView,
    shortcuts::{
        self, LockDesk, OpenAutomation, OpenEvaluation, OpenJournal, OpenLearn, OpenSettings,
        OpenStrategies, OpenStudio, QuitDesk, StopNewOrders, ToggleAmounts, ToggleNotices,
    },
    sign_in_window::{Offer, SignInView},
    signals::SignalDesk,
    sound::{self, Cue, SoundOut},
    stats::FrameStats,
    strategies_window::StrategiesView,
    studio::{
        StudioRunner, chat::Conversation, decision::DecisionModels, documents::Documents,
        media::Media, models::ModelShelf, train::Training,
    },
    studio_window::StudioView,
    top_bar,
    tray::{self, Tray, TrayCommand},
    video::VideoStore,
    voice::{Say, Voice},
    watchlist::WatchStore,
    widgets::{COMING_PANEL, WidgetKind},
    workspace::Workspace,
};

/// What closing the main window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnClose {
    /// Hide to the tray; the desk keeps running.
    HideToTray,
    /// Ask whether to quit.
    AskToQuit,
}

/// What closing the main window does, given whether a tray icon exists,
/// whether something shows it and whether Settings asks to keep running in
/// the tray.
#[must_use]
pub const fn on_close(tray: bool, shown: bool, to_tray: bool) -> OnClose {
    if tray && shown && to_tray {
        OnClose::HideToTray
    } else {
        OnClose::AskToQuit
    }
}

/// The running desk.
pub struct Desk {
    /// The command line.
    pub options: Options,
    /// The market: live prices from Upstox in Practice, for the chart and
    /// the watchlists.
    pub market: Entity<Market>,
    /// The Upstox price feed, kept alive here: it follows Practice and the
    /// engine session by itself.
    _live: Entity<LiveFeed>,
    /// The order journal and the kill switch and breaker.
    pub account: Entity<Account>,
    /// The watchlists and saved scans, kept in their own file beside the
    /// layout.
    pub watch: Entity<WatchStore>,
    /// The saved videos, kept in their own file beside the layout.
    pub videos: Entity<VideoStore>,
    /// The basket the options tools share, kept in memory for this run.
    pub basket: Entity<BasketStore>,
    /// What each link colour follows.
    pub links: Entity<LinkBus>,
    /// The look and the day's result.
    pub appearance: Entity<Appearance>,
    /// Whether the desk is locked.
    pub desk_lock: Entity<DeskLock>,
    /// The chart's frame timing.
    pub stats: Entity<FrameStats>,
    /// Asks for the layout to be saved.
    pub save: Entity<SaveRequest>,
    /// The notice history and what its drawer shows.
    pub notices: Entity<NoticeLog>,
    /// What the saved scans matched, for their alerts.
    scan_watch: ScanWatch,
    /// The idle lock, the scalper hotkeys, the sounds switch, the display
    /// name and what closing the window does.
    pub prefs: Prefs,
    /// The section the Settings window shows; the profile menu can ask for
    /// one.
    pub settings_section: Section,
    /// The engine installed beside the desk, which ends when the desk does.
    /// `None` when the desk was built from source.
    _own_engine: Option<OwnEngine>,
    /// The link to the engine on this computer, which the System section
    /// reads. Signed out when the desk locks or quits.
    pub engine: Entity<EngineLink>,
    /// The desk's mode (Practice, or none in effect) and the engine's
    /// Practice account, read while in Practice.
    pub practice: Entity<PracticeDesk>,
    /// The Live orders that need the person.
    pub live_orders: Entity<LiveOrders>,
    /// The stops the broker keeps for days, and the positions without one.
    pub kept_stops: Entity<KeptStops>,
    /// The open positions, which keep the computer awake.
    pub awake: Entity<Awake>,
    /// The prices the user waits for.
    pub price_alerts: Entity<PriceAlerts>,
    /// What automation tells: scan matches, schedules, the day's report.
    pub automation_news: Entity<AutomationNews>,
    _safety_notices: Entity<SafetyNotices>,
    /// What changed at the brokers while FlintTrade was not looking.
    pub account_changes: Entity<ChangesRead>,
    /// The desk's connection to the Unsloth Studio the user runs, which
    /// the Studio window shows. Its key is dropped when the desk quits.
    pub studio: Entity<StudioRunner>,
    /// The Assistant's one conversation with Studio, which the Studio
    /// window's Assistant tab and every Assistant widget share. Kept in
    /// memory only; it has no tools and never places an order.
    pub assistant: Entity<Conversation>,
    /// The decision model's picker, which the Studio window's Decision
    /// model tab drives. It changes Studio's Decision API settings only on
    /// the user's press, outside market hours, and never places an order.
    pub decision_models: Entity<DecisionModels>,
    /// The decision model's connection for AI's orders.
    pub ai_orders: Entity<AiOrders>,
    /// Training in Studio, which the Studio window's Train tab drives. It
    /// only makes a model and never places an order.
    pub training: Entity<Training>,
    /// The adopted signal model the charts and the option chain score
    /// with, read from the workspace's models folder.
    pub signals: Entity<SignalDesk>,
    /// The Models tab's state: a model's quantisations, their fit,
    /// downloads, loading one for the Assistant and llama.cpp's updates.
    /// It never places an order.
    pub models: Entity<ModelShelf>,
    /// The Documents tab's state: Studio's knowledge bases, a search of
    /// one, and the latest data recipe run. It reads and searches only, and
    /// never places an order.
    pub documents: Entity<Documents>,
    /// The Media tab's state: Studio's speech models, loading one on the
    /// processor, a recorded journal note turned into text, and which
    /// image and video models Studio holds. It never places an order.
    pub media: Entity<Media>,
    /// Where the sounds are played.
    sound: Box<dyn SoundOut>,
    /// The voice that reads notices aloud, when this computer has one.
    voice: Option<Voice>,
    /// Whether the desk was locked when last looked at, to play the start
    /// sound on unlocking.
    was_locked: bool,
    /// The last key press, click, scroll or pointer move, for the idle lock.
    pub last_input: Rc<Cell<Instant>>,
    /// What the graphics check found, once the main window is open.
    pub gpu: Option<GpuCheck>,
    /// The quit question is showing.
    pub quit_asked: bool,
    main: Option<(AnyWindowHandle, WeakEntity<Workspace>)>,
    opening_main: bool,
    settings: Option<AnyWindowHandle>,
    opening_settings: bool,
    journal: Option<AnyWindowHandle>,
    opening_journal: bool,
    strategies: Option<AnyWindowHandle>,
    opening_strategies: bool,
    learn: Option<AnyWindowHandle>,
    opening_learn: bool,
    live_check: Option<AnyWindowHandle>,
    opening_live_check: bool,
    /// The position the Position window shows.
    pub managed: Option<String>,
    position_window: Option<AnyWindowHandle>,
    opening_position: bool,
    kept_window: Option<AnyWindowHandle>,
    opening_kept_stops: bool,
    sign_in: Option<AnyWindowHandle>,
    opening_sign_in: bool,
    /// The Go Live window, while it is open.
    go_live: Option<AnyWindowHandle>,
    opening_go_live: bool,
    /// When the sign-in window opens by itself.
    sign_in_offer: Offer,
    automation: Option<AnyWindowHandle>,
    opening_automation: bool,
    evaluation: Option<AnyWindowHandle>,
    opening_evaluation: bool,
    studio_window: Option<AnyWindowHandle>,
    opening_studio: bool,
    first_run: Option<AnyWindowHandle>,
    opening_first_run: bool,
    /// The setup window has opened by itself once.
    setup_offered: bool,
    tray: Option<Tray>,
    tray_shown: bool,
    applied: Appearance,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// The running desk, for code that has only the app.
pub struct DeskHandle(pub Entity<Desk>);

impl Global for DeskHandle {}

/// Starts the engine installed beside the desk, if there is one. A bench run
/// starts nothing.
fn start_own_engine(options: &Options, prefs: &Prefs) -> Option<OwnEngine> {
    if options.bench.is_some() {
        return None;
    }
    let program = launch::installed()?;
    let address = Address::parse(&prefs.engine_url).ok()?;
    let logs = options.log.parent().unwrap_or(Path::new("."));
    match launch::start(&program, address, options.workspace.as_deref(), logs) {
        Ok(engine) => {
            logbook::note(&format!("engine: started {}", program.display()));
            Some(engine)
        }
        Err(e) => {
            logbook::note(&format!("engine: cannot start {} ({e})", program.display()));
            None
        }
    }
}

impl Desk {
    /// The running desk.
    #[must_use]
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<DeskHandle>().0.clone()
    }

    /// The running desk, if it has started.
    #[must_use]
    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<DeskHandle>().map(|handle| handle.0.clone())
    }

    /// Starts the desk: the shared state, the shortcuts, the tray and the
    /// main window.
    pub fn start(options: Options, guard: Guard, cx: &mut App) {
        // The tray keeps the desk running with no window open; without a
        // tray the main window's close handler asks to quit.
        cx.set_quit_mode(QuitMode::Explicit);
        let desk = cx.new(|cx| Self::new(options, guard, cx));
        let own = desk.read(cx).prefs.shortcuts.clone();
        shortcuts::bind(&own, cx);
        cx.set_global(DeskHandle(desk.clone()));
        register_panels(&desk, cx);

        cx.on_action(|_: &OpenSettings, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_settings(cx));
        });
        cx.on_action(|_: &OpenJournal, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_journal(cx));
        });
        cx.on_action(|_: &OpenStrategies, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_strategies(cx));
        });
        cx.on_action(|_: &OpenLearn, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_learn(cx));
        });
        cx.on_action(|_: &OpenAutomation, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_automation(cx));
        });
        cx.on_action(|_: &OpenEvaluation, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_evaluation(cx));
        });
        cx.on_action(|_: &OpenStudio, cx| {
            Self::global(cx).update(cx, |d, cx| d.open_studio(cx));
        });
        cx.on_action(|_: &QuitDesk, cx| {
            Self::global(cx).update(cx, |d, cx| d.ask_quit(cx));
        });
        cx.on_action(|_: &LockDesk, cx| {
            Self::global(cx).update(cx, |d, cx| d.lock(cx));
        });
        // It only stops new orders, so it works with the desk locked too.
        cx.on_action(|_: &StopNewOrders, cx| order_gate::stop_orders(false, None, cx));
        cx.on_action(|_: &ToggleAmounts, cx| {
            Desk::global(cx).update(cx, Self::toggle_amounts);
        });
        cx.on_action(|_: &ToggleNotices, cx| {
            let log = Self::global(cx).read(cx).notices.clone();
            log.update(cx, |l, cx| {
                l.board.open = !l.board.open;
                cx.notify();
            });
        });

        let closed = cx.on_window_closed({
            let desk = desk.downgrade();
            move |cx, id| {
                let _ = desk.update(cx, |d, cx| d.window_closed(id, cx));
            }
        });
        desk.update(cx, |d, cx| {
            d._subs.push(closed);
            d.start_tray(cx);
            d.show_main(cx);
            // The bench measures frames: it neither looks nor asks.
            if d.options.bench.is_none() {
                d.engine.update(cx, |link, cx| link.first_look(cx));
            }
            if !d.was_locked {
                d.play(Cue::Start);
            }
        });
    }

    fn new(options: Options, guard: Guard, cx: &mut Context<'_, Self>) -> Self {
        let market = cx.new(|_| Market::empty());
        let account = cx.new(|_| Account::default());
        let watch = cx.new(|_| WatchStore::new(&options.layout));
        let videos = cx.new(|_| VideoStore::new(&options.layout));
        let basket = cx.new(|_| BasketStore::default());
        let links = cx.new(LinkBus::new);
        let look = settings::read_look(&options.layout);
        let prefs = settings::read_prefs(&options.layout);
        let keep_awake = prefs.keep_awake;
        let initial = Appearance {
            look,
            day: DayResult::None,
        };
        hidden_amounts::set(initial.look.hide_amounts, cx);
        look::apply(initial.look, initial.day, cx);
        let appearance = cx.new(|_| initial);
        let desk_lock = cx.new(|_| DeskLock::new(guard));
        let own_engine = start_own_engine(&options, &prefs);
        let engine = cx.new(|cx| EngineLink::new(&prefs.engine_url, cx));
        let practice = {
            let engine = engine.clone();
            cx.new(|cx| PracticeDesk::new(engine, cx))
        };
        let live = {
            let (practice, engine, market, watch, links) = (
                practice.clone(),
                engine.clone(),
                market.clone(),
                watch.clone(),
                links.clone(),
            );
            cx.new(|cx| LiveFeed::new(practice, engine, market, watch, links, cx))
        };
        let stats = cx.new(|_| FrameStats::new(None));
        let save = cx.new(|_| SaveRequest);
        // A bench run keeps its notices in memory, so it writes nothing.
        let workspace = if options.bench.is_some() {
            None
        } else {
            pin::place::resolve(options.workspace.as_deref())
        };
        let history = if options.bench.is_some() {
            History::in_memory()
        } else {
            History::open(&notices::place(workspace.as_deref(), &options.layout))
        };
        let studio = cx.new(|cx| StudioRunner::new(prefs.studio_address(), cx));
        let assistant = cx.new(|cx| Conversation::new(studio.clone(), cx));
        let training = cx.new(|cx| Training::new(studio.clone(), cx));
        let signals = cx.new(|cx| SignalDesk::new(workspace.as_deref(), cx));
        let models =
            cx.new(|cx| ModelShelf::new(studio.clone(), assistant.clone(), training.clone(), cx));
        let documents = cx.new(|cx| Documents::new(studio.clone(), cx));
        let media = cx.new(|cx| Media::new(studio.clone(), cx));
        let notices = cx.new(|_| NoticeLog {
            history,
            board: notices::Board::default(),
        });
        let decision_models = cx
            .new(|cx| DecisionModels::new(studio.clone(), training.clone(), assistant.clone(), cx));
        let ai_orders = cx.new(|cx| {
            let engine = practice.read(cx).engine().clone();
            AiOrders::new(
                studio.clone(),
                decision_models.clone(),
                engine,
                prefs.decision_folder.clone(),
                cx,
            )
        });

        let on_look = cx.observe(&appearance, |this, appearance, cx| {
            let now = *appearance.read(cx);
            this.apply(now, cx);
        });
        // The day's result tints the P&L theme, and the MTM breaker watches
        // every reading of the Practice account, not only orders.
        let on_practice = {
            let account = account.clone();
            cx.observe(&practice, move |this, _, cx| {
                let loss = order_gate::current_mtm(this, cx);
                this.set_day(day_result(loss), cx);
                if this.practice.read(cx).limits().is_none()
                    && account.read(cx).halt().is_none()
                    && loss.is_some_and(|loss| order_gate::breached(loss, order_gate::MTM_LIMIT))
                {
                    let main = this.main.as_ref().map(|(handle, _)| *handle);
                    cx.defer(move |cx| trip_breaker(main, cx));
                }
            })
        };
        // The saved scans are worked out again as each candle closes, once
        // a market is there to scan.
        let on_tick = cx.observe(&market, move |this, market, cx| {
            let events = this.watch_scans(&market, cx);
            if !events.is_empty() {
                let main = this.main.as_ref().map(|(handle, _)| *handle);
                cx.defer(move |cx| {
                    for event in &events {
                        announce_in(main, event, cx);
                    }
                });
            }
        });
        let on_lock = cx.observe(&desk_lock, |this, desk_lock, cx| {
            let locked = desk_lock.read(cx).is_locked();
            if locked && !this.was_locked {
                // A locked desk keeps no engine session.
                this.engine.update(cx, |link, cx| link.sign_out(cx));
            }
            if !locked {
                this.last_input.set(Instant::now());
                if this.was_locked {
                    this.play(Cue::Start);
                }
            }
            this.was_locked = locked;
            this.offer_setup(cx);
            if let Some(tray) = &this.tray {
                tray.set_lock_enabled(desk_lock.read(cx).has_pin());
            }
            cx.notify();
        });

        // A FlintTrade with no account yet opens its setup by itself, once.
        let on_engine = cx.observe(&engine, |this, _, cx| this.offer_setup(cx));

        // The idle lock runs while the window is hidden too.
        let idle = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(IDLE_CHECK).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.last_input.get().elapsed() >= this.prefs.idle_lock() {
                        this.desk_lock.update(cx, |l, cx| l.lock(cx));
                    }
                }) else {
                    break;
                };
            }
        });

        // The bench measures frames, not sounds.
        let sound: Box<dyn SoundOut> = if options.bench.is_some() {
            Box::new(sound::Silent)
        } else {
            sound::output(settings::sounds_dir(&options.layout))
        };
        let voice = options.bench.is_none().then(Voice::find).flatten();
        let was_locked = desk_lock.read(cx).is_locked();

        Self {
            options,
            market,
            account,
            watch,
            videos,
            basket,
            links,
            appearance,
            desk_lock,
            stats,
            save,
            notices,
            scan_watch: ScanWatch::default(),
            prefs,
            sound,
            voice,
            was_locked,
            last_input: Rc::new(Cell::new(Instant::now())),
            gpu: None,
            quit_asked: false,
            main: None,
            opening_main: false,
            settings: None,
            opening_settings: false,
            journal: None,
            opening_journal: false,
            strategies: None,
            opening_strategies: false,
            learn: None,
            opening_learn: false,
            live_check: None,
            opening_live_check: false,
            managed: None,
            position_window: None,
            opening_position: false,
            kept_window: None,
            opening_kept_stops: false,
            sign_in: None,
            opening_sign_in: false,
            go_live: None,
            opening_go_live: false,
            sign_in_offer: Offer::default(),
            automation: None,
            opening_automation: false,
            evaluation: None,
            opening_evaluation: false,
            studio_window: None,
            opening_studio: false,
            first_run: None,
            opening_first_run: false,
            setup_offered: false,
            settings_section: Section::FIRST,
            _own_engine: own_engine,
            account_changes: {
                let engine = engine.clone();
                cx.new(|cx| ChangesRead::new(engine, cx))
            },
            engine,
            automation_news: {
                let engine = practice.read(cx).engine().clone();
                cx.new(|cx| AutomationNews::new(engine, cx))
            },
            price_alerts: {
                let engine = practice.read(cx).engine().clone();
                cx.new(|cx| PriceAlerts::new(engine, cx))
            },
            awake: { cx.new(|cx| Awake::new(&practice, keep_awake, cx)) },
            _safety_notices: {
                let engine = practice.read(cx).engine().clone();
                cx.new(|cx| SafetyNotices::new(engine, cx))
            },
            kept_stops: {
                let practice = practice.clone();
                cx.new(|cx| KeptStops::new(practice, cx))
            },
            live_orders: {
                let practice = practice.clone();
                cx.new(|cx| LiveOrders::new(practice, cx))
            },
            practice,
            _live: live,
            decision_models,
            ai_orders,
            studio,
            assistant,
            training,
            signals,
            models,
            documents,
            media,
            tray: None,
            tray_shown: false,
            applied: initial,
            _subs: vec![on_look, on_practice, on_tick, on_lock, on_engine],
            _tasks: vec![idle],
        }
    }

    /// What closing the main window does now.
    #[must_use]
    pub fn on_close(&self) -> OnClose {
        on_close(
            self.tray.is_some(),
            self.tray_shown,
            self.prefs.close_to_tray,
        )
    }

    /// Whether the tray icon is shown, so closing can hide the desk there.
    #[must_use]
    pub fn tray_shown(&self) -> bool {
        self.tray.is_some() && self.tray_shown
    }

    /// Plays `cue`, unless sounds are off. The safety alert cannot be
    /// silenced while Live is on; Live stays locked on this desk.
    pub fn play(&self, cue: Cue) {
        if sound::audible(cue, self.prefs.sounds, top_bar::LIVE_OPEN) {
            self.sound.play(cue);
        }
    }

    /// Reads `event` aloud, when the user turned that on, once its own sound
    /// is over.
    pub fn read_out(&self, event: &notices::Event, cx: &App) {
        let locked = self.desk_lock.read(cx).is_locked();
        let Some((voice, words)) = self
            .voice
            .as_ref()
            .zip(event.aloud(self.prefs.aloud, locked))
        else {
            return;
        };
        let cue = event.cue();
        let heard = event.loud() && sound::audible(cue, self.prefs.sounds, top_bar::LIVE_OPEN);
        voice.say(Say {
            words,
            safety: event.sticky(),
            after: if heard {
                sound::length(cue)
            } else {
                Duration::ZERO
            },
        });
    }

    /// Lets the user hear the voice, whatever is turned on.
    pub fn hear(&self) {
        if let Some(voice) = &self.voice {
            voice.say(Say {
                words: spoken(spoken_words::SAMPLE),
                safety: false,
                after: Duration::ZERO,
            });
        }
    }

    /// Whether this computer has a voice.
    #[must_use]
    pub const fn voice_available(&self) -> bool {
        self.voice.is_some()
    }

    /// The saved scans' alerts for a candle that has just closed: what
    /// started to match since the last one.
    fn watch_scans(&mut self, market: &Entity<Market>, cx: &App) -> Vec<notices::Event> {
        let Some(feed) = market.read(cx).feed.as_ref() else {
            return Vec::new();
        };
        let mark = scan_view::closed_mark(feed);
        if !self.scan_watch.due(mark) {
            return Vec::new();
        }
        let now: Vec<_> = self
            .watch
            .read(cx)
            .lists
            .scans
            .iter()
            .filter(|scan| scan.usable())
            .map(|scan| {
                let found = scan_view::matches(scan, feed)
                    .into_iter()
                    .map(|m| m.instrument)
                    .collect();
                (scan.id, scan.name.clone(), found)
            })
            .collect();
        self.scan_watch.look(mark, &now)
    }

    /// Plays `cue` whatever the switch says, for the previews in Settings.
    pub fn preview(&self, cue: Cue) {
        self.sound.play(cue);
    }

    /// Whether this computer can play the desk's sounds.
    #[must_use]
    pub fn sounds_available(&self) -> bool {
        self.sound.available()
    }

    /// Where the log is written, when it is open.
    #[must_use]
    pub fn log_path(&self) -> Option<PathBuf> {
        logbook::path()
    }

    /// Notes what the graphics check found, the first time.
    pub fn set_gpu(&mut self, gpu: GpuCheck, cx: &mut Context<'_, Self>) {
        if self.gpu.as_ref() != Some(&gpu) {
            logbook::note(&gpu.line());
            self.gpu = Some(gpu);
            cx.notify();
        }
    }

    /// Changes the look; it is applied and saved by the observer.
    pub fn set_look(&mut self, look: Look, cx: &mut Context<'_, Self>) {
        // Before the widgets hear of it, as they draw again at once.
        hidden_amounts::set(look.hide_amounts, cx);
        self.appearance.update(cx, |a, cx| {
            if a.look != look {
                a.look = look;
                cx.notify();
            }
        });
    }

    /// Hides the account's amounts, or shows them again.
    pub fn toggle_amounts(&mut self, cx: &mut Context<'_, Self>) {
        let look = self.appearance.read(cx).look;
        let hide_amounts = !look.hide_amounts;
        self.set_look(
            Look {
                hide_amounts,
                ..look
            },
            cx,
        );
    }

    /// Changes and saves the desk's settings: the idle lock, the hotkeys,
    /// the sounds switch, the display name or what closing the window does.
    pub fn set_prefs(&mut self, prefs: Prefs, cx: &mut Context<'_, Self>) {
        let prefs = prefs.clamped();
        if prefs == self.prefs {
            return;
        }
        let path = settings::prefs_path(&self.options.layout);
        if let Err(e) = settings::write_json(&path, &prefs) {
            logbook::note(&format!("settings: could not save {}: {e}", path.display()));
        }
        let url = prefs.engine_url.clone();
        if prefs.shortcuts != self.prefs.shortcuts {
            shortcuts::rebind(&self.prefs.shortcuts, &prefs.shortcuts, cx);
        }
        if prefs.keep_awake != self.prefs.keep_awake {
            let on = prefs.keep_awake;
            self.awake.update(cx, |awake, cx| awake.turn(on, cx));
        }
        self.prefs = prefs;
        self.engine.update(cx, |link, cx| link.set_url(&url, cx));
        cx.notify();
    }

    /// Locks the desk, if a PIN guards it.
    pub fn lock(&mut self, cx: &mut Context<'_, Self>) {
        self.desk_lock.update(cx, |l, cx| l.lock(cx));
    }

    /// Brings the main window to the front, or opens it again from the tray.
    pub fn show_main(&mut self, cx: &mut Context<'_, Self>) {
        cx.activate(true);
        if let Some((handle, _)) = self.main {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.main = None;
        }
        if self.opening_main {
            return;
        }
        self.opening_main = true;
        let desk = cx.entity();
        // Opened after this update, since the window's view reads the desk.
        cx.defer(move |cx| open_main(desk, cx));
    }

    /// Opens Settings on `section`, or brings it to the front there.
    pub fn open_settings_at(&mut self, section: Section, cx: &mut Context<'_, Self>) {
        if self.settings_section != section {
            self.settings_section = section;
            cx.notify();
        }
        self.open_settings(cx);
    }

    /// Opens Settings on the section it last showed, or brings it to the
    /// front.
    pub fn open_settings(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.settings {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.settings = None;
        }
        if self.opening_settings {
            return;
        }
        self.opening_settings = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_settings(desk, cx));
    }

    /// Opens the Journal, or brings it to the front.
    pub fn open_journal(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.journal {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.journal = None;
        }
        if self.opening_journal {
            return;
        }
        self.opening_journal = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_journal(desk, cx));
    }

    /// Opens the Strategies window, or brings it to the front.
    pub fn open_strategies(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.strategies {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.strategies = None;
        }
        if self.opening_strategies {
            return;
        }
        self.opening_strategies = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_strategies(desk, cx));
    }

    /// Opens the Learn window, or brings it to the front.
    pub fn open_learn(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.learn {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.learn = None;
        }
        if self.opening_learn {
            return;
        }
        self.opening_learn = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_learn(desk, cx));
    }

    /// Opens the Live orders window, or brings it to the front.
    pub fn open_live_check(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.live_check {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.live_check = None;
        }
        if self.opening_live_check {
            return;
        }
        self.opening_live_check = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_live_check(desk, cx));
    }

    /// Opens the Position window on the one with this key, or brings it to
    /// the front with that one.
    pub fn open_position(&mut self, key: String, cx: &mut Context<'_, Self>) {
        self.managed = Some(key);
        cx.notify();
        if let Some(handle) = self.position_window {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.position_window = None;
        }
        if self.opening_position {
            return;
        }
        self.opening_position = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_position_window(desk, cx));
    }

    /// Opens the Stops at your broker window, or brings it to the front.
    pub fn open_kept_stops(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.kept_window {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.kept_window = None;
        }
        if self.opening_kept_stops {
            return;
        }
        self.opening_kept_stops = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_kept_window(desk, cx));
    }

    /// Opens the sign-in window, or brings it to the front.
    pub fn open_sign_in(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.sign_in {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.sign_in = None;
        }
        if self.opening_sign_in {
            return;
        }
        self.opening_sign_in = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_sign_in(desk, cx));
    }

    /// Opens the Go Live window, or brings it to the front.
    pub fn open_go_live(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.go_live {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.go_live = None;
        }
        if self.opening_go_live {
            return;
        }
        self.opening_go_live = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_go_live(desk, cx));
    }

    /// Opens the Automation window, or brings it to the front.
    pub fn open_automation(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.automation {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.automation = None;
        }
        if self.opening_automation {
            return;
        }
        self.opening_automation = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_automation(desk, cx));
    }

    /// Opens the Evaluation window, or brings it to the front.
    pub fn open_evaluation(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.evaluation {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.evaluation = None;
        }
        if self.opening_evaluation {
            return;
        }
        self.opening_evaluation = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_evaluation(desk, cx));
    }

    /// Opens the Studio window, or brings it to the front.
    pub fn open_studio(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.studio_window {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.studio_window = None;
        }
        if self.opening_studio {
            return;
        }
        self.opening_studio = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_studio(desk, cx));
    }

    /// Opens the setup window when the engine first says it is needed, once
    /// the desk is unlocked; closed, it opens again only from Settings. With
    /// setup done, asks for the password whenever there is no session
    /// ([`Offer`]).
    fn offer_setup(&mut self, cx: &mut Context<'_, Self>) {
        let needed = self.engine.read(cx).need().is_some();
        if needed && !self.setup_offered && !self.was_locked && self.options.bench.is_none() {
            self.setup_offered = true;
            self.open_first_run(cx);
        }
        let state = self.engine.read(cx).state();
        // Setup signs in by itself at its end.
        let setting_up = needed || self.first_run.is_some() || self.opening_first_run;
        if self.sign_in_offer.look(state, setting_up, self.was_locked)
            && self.options.bench.is_none()
        {
            self.open_sign_in(cx);
        }
    }

    /// Opens the setup window, or brings it to the front.
    pub fn open_first_run(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(handle) = self.first_run {
            if window_open(handle, cx) {
                bring_to_front(handle, cx);
                return;
            }
            self.first_run = None;
        }
        if self.opening_first_run {
            return;
        }
        self.opening_first_run = true;
        let desk = cx.entity();
        cx.defer(move |cx| open_first_run(desk, cx));
    }

    /// Looks for the PIN setup has just given the account, so the desk can
    /// be locked without starting it again. It stays open now.
    pub fn find_pin(&mut self, cx: &mut Context<'_, Self>) {
        let explicit = self.options.workspace.clone();
        let look = cx
            .background_executor()
            .spawn(async move { Guard::from_found(pin::find(explicit.as_deref())) });
        cx.spawn(async move |this, cx| {
            let (guard, line) = look.await;
            logbook::note(&line);
            let _ = this.update(cx, |this, cx| {
                this.desk_lock.update(cx, |l, cx| l.take_guard(guard, cx));
            });
        })
        .detach();
    }

    /// Lays the main window out with `templates` and brings it to the front.
    pub fn lay_out(&mut self, templates: Vec<layouts::Template>, cx: &mut Context<'_, Self>) {
        self.show_main(cx);
        let Some((handle, workspace)) = self.main.clone() else {
            return;
        };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = workspace.update(cx, |w, cx| w.lay_out(&templates, window, cx));
            });
        });
    }

    /// Shows the quit question in the main window. Settings, where it can be
    /// asked for, is closed first: it would stay over the question.
    pub fn ask_quit(&mut self, cx: &mut Context<'_, Self>) {
        self.quit_asked = true;
        self.kept_stops.update(cx, KeptStops::refresh);
        if let Some(settings) = self.settings.take() {
            // After this update, since the press may have come from there.
            cx.defer(move |cx| {
                let _ = settings.update(cx, |_, window, _| window.remove_window());
            });
        }
        self.show_main(cx);
        cx.notify();
    }

    /// Closes the quit question; the desk keeps running.
    pub fn keep_running(&mut self, cx: &mut Context<'_, Self>) {
        self.quit_asked = false;
        cx.notify();
    }

    /// Saves the layout and quits. Called by the quit question's Quit
    /// button, and by an update the user started, which waits for it.
    pub fn quit_now(&mut self, cx: &mut Context<'_, Self>) {
        if let Some((_, workspace)) = &self.main {
            let _ = workspace.update(cx, |w, cx| w.save_now(cx));
        }
        logbook::note("desk: quit");
        cx.quit();
    }

    /// The main window is about to close: hide to the tray, or ask to quit.
    /// Returns whether the window may close.
    pub fn main_closing(&mut self, cx: &mut Context<'_, Self>) -> bool {
        match self.on_close() {
            OnClose::HideToTray => {
                if let Some((_, workspace)) = self.main.take() {
                    let _ = workspace.update(cx, |w, cx| w.save_now(cx));
                }
                self.quit_asked = false;
                logbook::note("desk: window closed; still running in the tray");
                true
            }
            OnClose::AskToQuit => {
                self.quit_asked = true;
                self.kept_stops.update(cx, KeptStops::refresh);
                cx.notify();
                false
            }
        }
    }

    fn window_closed(&mut self, id: WindowId, cx: &mut Context<'_, Self>) {
        if self.settings.is_some_and(|h| h.window_id() == id) {
            self.settings = None;
        }
        if self.journal.is_some_and(|h| h.window_id() == id) {
            self.journal = None;
        }
        if self.strategies.is_some_and(|h| h.window_id() == id) {
            self.strategies = None;
        }
        if self.learn.is_some_and(|h| h.window_id() == id) {
            self.learn = None;
        }
        if self.sign_in.is_some_and(|h| h.window_id() == id) {
            self.sign_in = None;
        }
        if self.go_live.is_some_and(|h| h.window_id() == id) {
            self.go_live = None;
        }
        if self.live_check.is_some_and(|h| h.window_id() == id) {
            self.live_check = None;
        }
        if self.position_window.is_some_and(|h| h.window_id() == id) {
            self.position_window = None;
        }
        if self.kept_window.is_some_and(|h| h.window_id() == id) {
            self.kept_window = None;
        }
        if self.automation.is_some_and(|h| h.window_id() == id) {
            self.automation = None;
        }
        if self.evaluation.is_some_and(|h| h.window_id() == id) {
            self.evaluation = None;
        }
        if self.studio_window.is_some_and(|h| h.window_id() == id) {
            self.studio_window = None;
        }
        if self.first_run.is_some_and(|h| h.window_id() == id) {
            self.first_run = None;
        }
        if self.main.as_ref().is_some_and(|(h, _)| h.window_id() == id) {
            self.main = None;
            // Closed without asking (by the system, say) and nothing to come
            // back from: the desk would run with no way to reach it.
            if self.on_close() == OnClose::AskToQuit {
                logbook::note("desk: window closed with no tray; quitting");
                cx.quit();
            }
        }
    }

    fn start_tray(&mut self, cx: &mut Context<'_, Self>) {
        if self.options.no_tray {
            logbook::note("tray: off (--no-tray); closing the window asks to quit");
            return;
        }
        let has_pin = self.desk_lock.read(cx).has_pin();
        match Tray::start(has_pin) {
            Ok(t) => self.tray = Some(t),
            Err(line) => {
                logbook::note(&format!("{line}; closing the window asks to quit"));
                return;
            }
        }
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(tray::POLL).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    let commands = this
                        .tray
                        .as_ref()
                        .map(Tray::take_commands)
                        .unwrap_or_default();
                    for command in commands {
                        this.tray_command(command, cx);
                    }
                }) else {
                    break;
                };
            }
        });
        // Whether anything shows the icon can change (a desktop extension
        // turned on or off), so it is asked again now and then.
        let host = cx.spawn(async move |this, cx| {
            let mut last = None;
            loop {
                let shown = cx.background_executor().spawn(tray::host_present()).await;
                let Ok(()) = this.update(cx, |this, _| {
                    this.tray_shown = shown;
                    if last != Some(shown) {
                        logbook::note(if shown {
                            "tray: icon shown; closing the window keeps the desk running there"
                        } else {
                            "tray: no tray host found; closing the window asks to quit"
                        });
                    }
                }) else {
                    break;
                };
                last = Some(shown);
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
            }
        });
        self._tasks.push(poll);
        self._tasks.push(host);
    }

    fn tray_command(&mut self, command: TrayCommand, cx: &mut Context<'_, Self>) {
        match command {
            TrayCommand::ShowDesk => self.show_main(cx),
            TrayCommand::Lock => self.lock(cx),
            TrayCommand::Settings => self.open_settings(cx),
            TrayCommand::Quit => self.ask_quit(cx),
        }
    }

    fn set_day(&mut self, day: DayResult, cx: &mut Context<'_, Self>) {
        self.appearance.update(cx, |a, cx| {
            if a.day != day {
                a.day = day;
                cx.notify();
            }
        });
    }

    /// Installs `now` if it paints differently from what is installed, and
    /// saves a changed look.
    fn apply(&mut self, now: Appearance, cx: &mut Context<'_, Self>) {
        let before = self.applied;
        if now.look != before.look {
            let path = settings::look_path(&self.options.layout);
            if let Err(e) = settings::write_json(&path, &now.look) {
                logbook::note(&format!("look: could not save {}: {e}", path.display()));
            }
        }
        if now.look != before.look || now.palette() != before.palette() {
            look::apply(now.look, now.day, cx);
            cx.refresh_windows();
        }
        self.applied = now;
    }
}

/// The registry rebuilds widgets from a saved layout by name. A widget
/// saved without its own link colour starts on the one in Settings.
fn register_panels(desk: &Entity<Desk>, cx: &mut App) {
    let d = desk.read(cx);
    let watch = d.watch.clone();
    let videos = d.videos.clone();
    let basket = d.basket.clone();
    let practice = d.practice.clone();
    let assistant = d.assistant.clone();
    let signals = d.signals.clone();
    let kept_stops = d.kept_stops.clone();
    let price_alerts = d.price_alerts.clone();
    let (m, a, st, sv, acc, ln) = (
        d.market.clone(),
        d.appearance.clone(),
        d.stats.clone(),
        d.save.clone(),
        d.account.clone(),
        d.links.clone(),
    );
    let saved_of = |info: &PanelInfo| match info {
        PanelInfo::Panel(v) => Some(v.clone()),
        _ => None,
    };
    {
        let (m, a, st, sv, ln, sg, bk, wa, pr) = (
            m.clone(),
            a.clone(),
            st.clone(),
            sv.clone(),
            ln.clone(),
            signals.clone(),
            basket.clone(),
            watch.clone(),
            practice.clone(),
        );
        register_panel(cx, chart::NAME, move |bcx, _, cx| {
            let saved = saved_of(&bcx.state().info);
            let link = a.read(cx).look.link_colour;
            let (m, a, st, sv, ln, sg, bk, wa, pr) = (
                m.clone(),
                a.clone(),
                st.clone(),
                sv.clone(),
                ln.clone(),
                sg.clone(),
                bk.clone(),
                wa.clone(),
                pr.clone(),
            );
            panel_handle(cx.new(|cx| {
                ChartPanel::new(m, a, ln, sv, st, sg, bk, wa, pr, saved.as_ref(), link, cx)
            }))
        });
    }
    // The scalper, and the order panel it replaced, which a layout saved
    // before it may still name.
    for name in [scalper::NAME, scalper::OLD_NAME] {
        let (m, a, ln, st, sv) = (m.clone(), a.clone(), ln.clone(), st.clone(), sv.clone());
        register_panel(cx, name, move |bcx, _, cx| {
            let saved = saved_of(&bcx.state().info);
            let link = a.read(cx).look.link_colour;
            let (m, a, ln, st, sv) = (m.clone(), a.clone(), ln.clone(), st.clone(), sv.clone());
            panel_handle(cx.new(|cx| ScalperPanel::new(m, a, ln, sv, st, saved.as_ref(), link, cx)))
        });
    }
    let handles = WidgetHandles {
        market: m,
        account: acc,
        appearance: a.clone(),
        links: ln,
        watch,
        videos,
        basket,
        save: sv,
        practice,
        assistant,
        signals,
        kept_stops,
        price_alerts,
    };
    for kind in [
        WidgetKind::OptionChain,
        WidgetKind::OpenInterest,
        WidgetKind::Straddle,
        WidgetKind::Depth,
        WidgetKind::OrderTicket,
        WidgetKind::Flow,
        WidgetKind::Ladder,
        WidgetKind::Parts,
        WidgetKind::Positions,
        WidgetKind::Portfolio,
        WidgetKind::Orders,
        WidgetKind::Watchlists,
        WidgetKind::Market,
        WidgetKind::News,
        WidgetKind::Company,
        WidgetKind::Brief,
        WidgetKind::Scanner,
        WidgetKind::Heatmap,
        WidgetKind::Commodities,
        WidgetKind::Currency,
        WidgetKind::Arbitrage,
        WidgetKind::Crypto,
        WidgetKind::PriceAlerts,
        WidgetKind::Dates,
        WidgetKind::OvernightRisk,
        WidgetKind::Seasonality,
        WidgetKind::Volatility,
        WidgetKind::Pairs,
        WidgetKind::Rotation,
        WidgetKind::Replay,
        WidgetKind::PastPrices,
        WidgetKind::CoveredCalls,
        WidgetKind::Rebalance,
        WidgetKind::GroupStop,
        WidgetKind::Assistant,
        WidgetKind::Pomodoro,
        WidgetKind::Calculator,
        WidgetKind::Video,
        WidgetKind::Safety,
        WidgetKind::Automation,
        WidgetKind::Agent,
        WidgetKind::Basket,
        WidgetKind::Payoff,
        WidgetKind::StrategyBuilder,
        WidgetKind::PnlDashboard,
    ] {
        let handles = handles.clone();
        register_panel(cx, kind.panel_name(), move |bcx, _, cx| {
            let saved = saved_of(&bcx.state().info);
            let link = handles.appearance.read(cx).look.link_colour;
            built_widget(kind, &handles, saved.as_ref(), link, cx).unwrap_or_else(|| {
                let a = handles.appearance.clone();
                panel_handle(cx.new(|cx| ComingPanel::new(a, saved.as_ref(), link, cx)))
            })
        });
    }
    // A placeholder saved before its widget was built opens the widget.
    register_panel(cx, COMING_PANEL, move |bcx, _, cx| {
        let saved = saved_of(&bcx.state().info);
        let link = a.read(cx).look.link_colour;
        if let Some(panel) = coming::named_widget(saved.as_ref())
            .and_then(|kind| built_widget(kind, &handles, saved.as_ref(), link, cx))
        {
            return panel;
        }
        let a = a.clone();
        panel_handle(cx.new(|cx| ComingPanel::new(a, saved.as_ref(), link, cx)))
    });
}

/// The day's result from the MTM the breaker watches, to the paisa: none
/// before anything is read.
fn day_result(mtm: Option<rust_decimal::Decimal>) -> DayResult {
    match mtm.map(|m| m.round_dp(2)) {
        Some(m) if m.is_sign_positive() && !m.is_zero() => DayResult::Profit,
        Some(m) if m.is_sign_negative() && !m.is_zero() => DayResult::Loss,
        _ => DayResult::None,
    }
}

/// Says `event` in the main window when it is open, else only as a sound
/// and a line in the history.
fn announce_in(main: Option<AnyWindowHandle>, event: &notices::Event, cx: &mut App) {
    let shown = main.is_some_and(|handle| {
        handle
            .update(cx, |_, window, cx| {
                notices::announce(event, Some(window), cx);
            })
            .is_ok()
    });
    if !shown {
        notices::announce(event, None, cx);
    }
}

/// Says `event` in the main window once nothing is being changed: a notice
/// reads the desk's mode, and stops the desk if that is being changed.
pub fn say_in_main(event: notices::Event, cx: &mut App) {
    cx.defer(move |cx| {
        let main = Desk::global(cx).read(cx).main.as_ref().map(|(h, _)| *h);
        announce_in(main, &event, cx);
    });
}

/// Trips the MTM breaker, with its notice in the main window when there is
/// one to show it in.
fn trip_breaker(main: Option<AnyWindowHandle>, cx: &mut App) {
    let shown = main.is_some_and(|handle| {
        handle
            .update(cx, |_, window, cx| {
                order_gate::watch_breaker(Some(window), cx);
            })
            .is_ok()
    });
    if !shown {
        order_gate::watch_breaker(None, cx);
    }
}

/// Whether the window is still open. Unlike updating it, this also holds
/// while the window is busy, as it is when one of its own key presses or
/// buttons asks for it.
fn window_open(handle: AnyWindowHandle, cx: &App) -> bool {
    cx.windows()
        .iter()
        .any(|w| w.window_id() == handle.window_id())
}

/// Brings an open window to the front once the current update is done.
fn bring_to_front(handle: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    });
}

fn open_main(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(desk::APP_NAME.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| cx.new(|cx| Workspace::new(desk, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_main = false;
            match result {
                Ok((handle, view)) => d.main = Some((handle, view.downgrade())),
                Err(e) => {
                    logbook::note(&format!("desk: cannot open the window ({e})"));
                    cx.quit();
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_settings(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(940.), px(692.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", desk::SETTINGS, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(640.), px(440.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| SettingsView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_settings = false;
            match result {
                Ok((handle, _)) => d.settings = Some(handle),
                Err(e) => logbook::note(&format!("settings: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_first_run(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(840.), px(660.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(first_run::TITLE.into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(640.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| FirstRunView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_first_run = false;
            match result {
                Ok((handle, _)) => d.first_run = Some(handle),
                Err(e) => logbook::note(&format!("setup: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_journal(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1040.), px(700.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", journal::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| JournalView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_journal = false;
            match result {
                Ok((handle, _)) => d.journal = Some(handle),
                Err(e) => logbook::note(&format!("journal: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_strategies(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(780.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", strategies::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| StrategiesView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_strategies = false;
            match result {
                Ok((handle, _)) => d.strategies = Some(handle),
                Err(e) => logbook::note(&format!("strategies: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_learn(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1180.), px(780.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", learn::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| LearnView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_learn = false;
            match result {
                Ok((handle, _)) => d.learn = Some(handle),
                Err(e) => logbook::note(&format!("learn: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_live_check(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(900.), px(640.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", live_orders::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(640.), px(420.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| LiveOrdersView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_live_check = false;
            match result {
                Ok((handle, _)) => d.live_check = Some(handle),
                Err(e) => logbook::note(&format!("live orders: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_position_window(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(560.), px(680.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", position::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(420.), px(420.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| PositionView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_position = false;
            match result {
                Ok((handle, _)) => d.position_window = Some(handle),
                Err(e) => logbook::note(&format!("position: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_kept_window(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(900.), px(640.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", kept_stops::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(640.), px(420.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| KeptStopsView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_kept_stops = false;
            match result {
                Ok((handle, _)) => d.kept_window = Some(handle),
                Err(e) => logbook::note(&format!("stops: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_sign_in(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(460.), px(330.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", system::SIGN_IN_TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(400.), px(260.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| SignInView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_sign_in = false;
            match result {
                Ok((handle, _)) => d.sign_in = Some(handle),
                Err(e) => logbook::note(&format!("sign in: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_go_live(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(480.), px(540.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", live_words::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(400.), px(360.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| GoLiveView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_go_live = false;
            match result {
                Ok((handle, _)) => d.go_live = Some(handle),
                Err(e) => logbook::note(&format!("go live: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_automation(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1040.), px(700.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", automation::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| AutomationView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_automation = false;
            match result {
                Ok((handle, _)) => d.automation = Some(handle),
                Err(e) => logbook::note(&format!("automation: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_evaluation(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1040.), px(720.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", evaluation::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| EvaluationView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_evaluation = false;
            match result {
                Ok((handle, _)) => d.evaluation = Some(handle),
                Err(e) => logbook::note(&format!("evaluation: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

fn open_studio(desk: Entity<Desk>, cx: &mut App) {
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(880.), px(680.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(format!("{} · {}", studio::TITLE, desk::APP_NAME).into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(640.), px(480.))),
        ..Default::default()
    };
    let opened = gpui_kit::open_window(window_options, cx, {
        let desk = desk.clone();
        move |window, cx| {
            let view = cx.new(|cx| StudioView::new(desk.clone(), window, cx));
            BehindLock::new(&desk, view, cx)
        }
    });
    cx.spawn(async move |cx| {
        let result = opened.await;
        desk.update(cx, |d, cx| {
            d.opening_studio = false;
            match result {
                Ok((handle, _)) => d.studio_window = Some(handle),
                Err(e) => logbook::note(&format!("studio: cannot open the window ({e})")),
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_day_follows_the_practice_mtm() {
        use std::str::FromStr;
        let d = |t: &str| rust_decimal::Decimal::from_str(t).expect("decimal");
        // Nothing read, outside Practice included: no result.
        assert_eq!(day_result(None), DayResult::None);
        assert_eq!(day_result(Some(d("0.004"))), DayResult::None);
        assert_eq!(day_result(Some(d("-0.004"))), DayResult::None);
        assert_eq!(day_result(Some(d("12.5"))), DayResult::Profit);
        assert_eq!(day_result(Some(d("-0.01"))), DayResult::Loss);
    }

    #[::core::prelude::v1::test]
    fn closing_hides_to_the_tray_only_when_it_can_come_back() {
        assert_eq!(on_close(true, true, true), OnClose::HideToTray);
        // An icon nobody shows, no icon, or --no-tray: ask to quit.
        assert_eq!(on_close(true, false, true), OnClose::AskToQuit);
        assert_eq!(on_close(false, true, true), OnClose::AskToQuit);
        assert_eq!(on_close(false, false, true), OnClose::AskToQuit);
        // Settings chose to ask: ask, even with a tray to hide in.
        for tray in [true, false] {
            for shown in [true, false] {
                assert_eq!(on_close(tray, shown, false), OnClose::AskToQuit);
            }
        }
    }
}
