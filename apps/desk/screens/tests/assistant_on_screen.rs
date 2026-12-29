//! The Assistant drawn by NSH's own engine, without a window: the host
//! sends the conversation, the screen shows it with each answer read as
//! Markdown, Send, Stop and New chat are posted to the host, a streamed
//! token changes only the last message's words in place, and the message
//! box is never drawn again, so it keeps what is being typed.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    assistant::{Assistant, Empty, Labels, Message},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;

fn start(screen: Screen) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, screen);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(480.0), px(560.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, host, acts)
}

fn show(host: &HostChannel, screen: Screen) {
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

/// Waits until the screen has posted `n` acts, and returns their actions.
fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    acts.lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect()
}

fn wait_all(app: &mut Headless, words: &[&str]) {
    for shown in words {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
}

fn assistant(messages: Vec<Message>, writing: bool, cleared: u64) -> Screen {
    Screen::Assistant(Box::new(Assistant {
        status: "Ready: chatting with qwen3-4b".into(),
        status_tone: Tone::Good,
        messages,
        empty: Empty {
            heading: "Ask the Assistant".into(),
            about: "It runs on this computer in Unsloth Studio.".into(),
            no_orders: "It cannot place orders or see your account.".into(),
        },
        hint: "Ask about the market".into(),
        labels: Labels {
            send: "Send".into(),
            stop: "Stop".into(),
            new_chat: "New chat".into(),
        },
        can_send: !writing,
        can_stop: writing,
        can_new_chat: !writing,
        cleared,
    }))
}

fn yours(text: &str) -> Message {
    Message {
        who: "You".into(),
        mine: true,
        text: text.into(),
        ..Message::default()
    }
}

fn answer(text: &str, writing: bool) -> Message {
    Message {
        who: "Assistant".into(),
        mine: false,
        text: text.into(),
        note: writing.then(|| ("Writing…".into(), Tone::Plain)),
        writing,
    }
}

#[test]
fn an_empty_chat_says_what_the_assistant_is_and_sends_what_is_typed() {
    let (mut app, host, acts) = start(assistant(Vec::new(), false, 0));
    wait_all(
        &mut app,
        &[
            "Ready: chatting with qwen3-4b",
            "Ask the Assistant",
            "It cannot place orders or see your account.",
        ],
    );
    // Nothing typed: Send does nothing.
    assert!(!app.screen().enabled("id:assistant-send").unwrap());
    app.type_text("id:assistant-box", "What is a straddle?")
        .expect("type");
    app.idle(Duration::from_millis(50)).expect("settle");
    assert!(app.screen().enabled("id:assistant-send").unwrap());
    app.press("id:assistant-send").expect("send");
    assert_eq!(
        acts_after(&mut app, &acts, 1),
        [Action::Send {
            text: "What is a straddle?".into()
        }]
    );
    // The box empties only once the host says it took the text.
    assert_eq!(
        app.screen().input_text("id:assistant-box").unwrap(),
        Some("What is a straddle?")
    );
    show(
        &host,
        assistant(
            vec![yours("What is a straddle?"), answer("", true)],
            true,
            1,
        ),
    );
    wait_all(&mut app, &["What is a straddle?", "Writing…"]);
    app.wait_for("label:Stop").expect("the stop button");
    assert_eq!(
        app.screen().input_text("id:assistant-box").unwrap(),
        Some("")
    );
    app.press("id:assistant-stop").expect("stop");
    assert_eq!(acts_after(&mut app, &acts, 2)[1], Action::Stop);
}

#[test]
fn a_streamed_token_appends_to_the_last_message_in_place() {
    let first = vec![
        yours("What is a straddle?"),
        answer("A **straddle** buys", true),
    ];
    let (mut app, host, _) = start(assistant(first, true, 1));
    // The answer is read as Markdown: no asterisks are left.
    wait_all(&mut app, &["A straddle buys", "Writing…"]);
    assert!(!app.screen().shows("A **straddle** buys"));
    let screen = app.screen();
    let list = screen.id("id:assistant-messages").expect("the list");
    let mine = screen.id("id:assistant-message-0").expect("your message");
    let last = screen.id("id:assistant-message-1").expect("the answer");
    let bubble = screen.id("id:assistant-text-1").expect("its words");
    let field = screen.id("id:assistant-box").expect("the box");
    // Typing goes on while the answer streams in.
    app.type_text("id:assistant-box", "And a strangle")
        .expect("type");
    for (i, more) in [
        " a call",
        " a call and a put",
        " a call and a put at one strike.",
    ]
    .iter()
    .enumerate()
    {
        let text = format!("A **straddle** buys{more}");
        show(
            &host,
            assistant(
                vec![yours("What is a straddle?"), answer(&text, i < 2)],
                i < 2,
                1,
            ),
        );
        let shown = format!("A straddle buys{more}");
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
        app.idle(Duration::from_millis(30)).expect("settle");
        let screen = app.screen();
        assert_eq!(screen.id("id:assistant-messages").unwrap(), list);
        assert_eq!(screen.id("id:assistant-message-0").unwrap(), mine);
        assert_eq!(
            screen.id("id:assistant-message-1").unwrap(),
            last,
            "a token keeps the last message's node"
        );
        assert_eq!(
            screen.id("id:assistant-text-1").unwrap(),
            bubble,
            "a token keeps its words' node"
        );
        assert_eq!(screen.id("id:assistant-box").unwrap(), field);
        assert_eq!(
            screen.input_text("id:assistant-box").unwrap(),
            Some("And a strangle"),
            "the box keeps what is being typed"
        );
    }
    assert!(
        !app.screen().shows("Writing…"),
        "the note goes when it ends"
    );
}

#[test]
fn new_chat_is_posted_and_an_emptied_chat_shows_what_the_assistant_is() {
    let (mut app, host, acts) = start(assistant(
        vec![yours("Hello"), answer("Hello. How can I help?", false)],
        false,
        1,
    ));
    wait_all(&mut app, &["Hello", "New chat"]);
    app.press("id:assistant-new-chat").expect("new chat");
    assert_eq!(acts_after(&mut app, &acts, 1), [Action::NewChat]);
    show(&host, assistant(Vec::new(), false, 1));
    app.wait_for("text:Ask the Assistant").expect("empty again");
    assert!(!app.screen().shows("Hello. How can I help?"));
}
