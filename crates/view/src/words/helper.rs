//! The AI that helps: coaching on the journal, answers from documents, and
//! what the AIs remember.

// What would be sent, and where.
/// The heading over it.
pub const SENT: &str = "What would be sent";
/// Under it.
pub const SENT_DETAIL: &str =
    "This is all of it, word for word. Nothing is sent until you press Send.";
/// To a model at the user's own place.
#[must_use]
pub fn to_own(model: &str) -> String {
    format!("It goes to {model}, on your own computer or network.")
}
/// To Unsloth Studio, whose loaded model answers.
pub const TO_STUDIO: &str =
    "It goes to the model loaded in Unsloth Studio. That is your own computer or network.";
/// To a company.
#[must_use]
pub fn to_company(model: &str, provider: &str) -> String {
    format!(
        "It goes over the internet to {provider}, to its model {model}. What {provider} keeps is up to its own rules, and it may charge you."
    )
}
/// Sends it.
pub const SEND: &str = "Send";
/// Leaves it.
pub const DONT_SEND: &str = "Don't send";
/// Opens the page where the AI is chosen.
pub const CHOOSE_AI: &str = "Choose the AI";
/// While it answers.
pub const ANSWERING: &str =
    "Your AI is answering. A model on your own computer can take a few minutes.";
/// Stops waiting.
pub const STOP_WAITING: &str = "Stop waiting";
/// The link was lost.
pub const NO_ANSWER: &str = "The engine didn't answer. Try again.";
/// An answer in another form.
pub const NOT_READ: &str = "The answer couldn't be read. Send it again, or choose another AI.";
/// The engine is too old.
pub const NOT_THERE: &str = "This engine has no AI help. Update FlintTrade.";
/// Who answered.
#[must_use]
pub fn answered_by(model: &str) -> String {
    format!("Written by {model}. An AI can be wrong. It is not investment advice.")
}

// Coaching.
/// The tab.
pub const COACH: &str = "Coach";
/// Under it.
pub const COACH_ABOUT: &str = "Your AI looks at the scores of the days above and says what went well, what keeps costing you, and what to try next.";
/// Puts the question together.
pub const COACH_LOOK: &str = "Look at my trades";
/// The note goes too.
pub const WITH_NOTE: &str = "Send today's note too";
/// Under it.
pub const WITH_NOTE_DETAIL: &str = "Your note stays out of it unless this is on.";
/// Nothing was closed.
pub const COACH_NEEDS_TRADES: &str =
    "There is nothing to coach on yet: no trade was closed on these days. Choose more days above.";
/// What went well.
pub const STRENGTHS: &str = "What went well";
/// What keeps happening.
pub const PATTERNS: &str = "What keeps costing you";
/// What to try.
pub const NEXT: &str = "What to try next";
/// Keeps one.
pub const REMEMBER: &str = "Remember this";
/// Kept.
pub const REMEMBERED: &str = "Remembered";
/// Under them.
pub const REMEMBER_DETAIL: &str = "Your AI for trading reads what you let it remember, and so does this one. It never changes a limit. See it all in Settings, under AI models.";
/// Asks again.
pub const AGAIN: &str = "Look again";
/// Three losses of the last five.
pub const MOOD_WARNING: &str =
    "Three of your last five closed trades lost money. Take your time over the next one.";
/// Four or more.
pub const MOOD_STOP: &str = "At least four of your last five closed trades lost money. A break may serve you better than another trade.";

// What the AIs remember.
/// The heading.
pub const MEMORY: &str = "What your AIs remember";
/// Under it.
pub const MEMORY_ABOUT: &str = "Your AI for trading and the AI that helps you read these notes with each question, so a cloud provider gets them too. Only you can add or forget one, and none of them changes a limit.";
/// No note.
pub const MEMORY_NONE: &str = "Nothing yet. Write a note, or keep one from the Journal's Coach.";
/// The note's column.
pub const MEMORY_NOTE: &str = "Note";
/// The day's column.
pub const MEMORY_ADDED: &str = "Added";
/// The box.
pub const MEMORY_BOX: &str = "For example: I don't trade in the first 15 minutes";
/// Adds it.
pub const MEMORY_ADD: &str = "Add note";
/// Added.
pub const MEMORY_KEPT: &str = "Your AIs will remember it.";
/// Takes one off.
pub const MEMORY_FORGET: &str = "Forget";
/// Taken off.
pub const MEMORY_GONE: &str = "Forgotten.";
/// While it is done.
pub const MEMORY_BUSY: &str = "Saving";

// Documents.
/// The page in Learn.
pub const DOCUMENTS: &str = "Your documents";
/// Under it.
pub const DOCUMENTS_ABOUT: &str = "Add your own trading notes, rules and strategy write-ups. Search finds passages in them and in the lessons, on this computer and without an AI.";
/// The search box.
pub const SEARCH_BOX: &str = "Ask or search, for example: when do I cut a loss?";
/// Searches.
pub const SEARCH: &str = "Search";
/// While it does.
pub const SEARCHING: &str = "Searching";
/// Nothing was found.
pub const NOTHING_FOUND: &str = "Nothing in your documents or the lessons has these words.";
/// Over the passages.
pub const FOUND: &str = "Found";
/// Answers from them.
pub const ASK: &str = "Answer from these with AI";
/// The lessons are public, a document is not.
pub const FROM_LESSON: &str = "Lesson";
/// A document's.
pub const FROM_DOCUMENT: &str = "Your document";
/// Over the answer.
pub const ANSWER: &str = "Answer";
/// The passages don't say.
pub const NOT_IN_THEM: &str = "These passages don't answer your question.";
/// Before the passages used.
#[must_use]
pub fn taken_from(names: &[String]) -> String {
    format!("From: {}", names.join(", "))
}
/// The list's heading.
pub const ADDED: &str = "Added documents";
/// None yet.
pub const NO_DOCUMENTS: &str = "You have added none. The lessons are searched all the same.";
/// Picks a file.
pub const ADD: &str = "Add a file";
/// Which files.
pub const ADD_DETAIL: &str = "Text, Markdown or CSV, up to 500 KB. For a PDF, save its text as a .txt file first. FlintTrade keeps its own copy, so add the file again after you change it.";
/// No window to pick one.
pub const NO_PICKER: &str = "Your system didn't open a window to pick a file.";
/// Another kind of file.
pub const WRONG_KIND: &str = "FlintTrade reads text, Markdown and CSV files here.";
/// Too long.
pub const TOO_LONG: &str = "This file is larger than 500 KB. Split it, and add each part.";
/// Not text.
pub const NOT_TEXT: &str = "FlintTrade couldn't read this file as text.";
/// Takes one off.
pub const REMOVE: &str = "Remove";
/// The name's column.
pub const NAME: &str = "Name";
/// The size's column.
pub const SIZE: &str = "Characters";
/// Added.
#[must_use]
pub fn document_added(name: &str) -> String {
    format!("{name} can be searched now.")
}
/// Removed.
pub const DOCUMENT_REMOVED: &str =
    "Removed FlintTrade's copy. Your own file is still where it was.";
