//! The Models page: AI providers, the AI of each job, and this computer.

/// A server the user runs.
pub const OWN_SERVER: &str = "Ollama, LM Studio or another local server";
/// A company FlintTrade does not know.
pub const OTHER: &str = "Another cloud provider";

// Why an AI may not be asked, or gave no answer. Each is a whole sentence.
/// It can be asked.
pub const READY: &str = "Ready.";
/// No Studio.
pub const NOT_CONNECTED: &str =
    "Unsloth Studio is not connected for AI orders. Connect it in the Unsloth Studio window.";
/// The warning was not accepted.
pub const WARN_FIRST: &str =
    "Read what this provider's rules say and accept it first, in Settings, under AI models.";
/// No key is kept.
pub const NO_KEY: &str =
    "FlintTrade has no key for this provider now. Connect it again in Settings, under AI models.";
/// The address changed after the test.
pub const MOVED: &str = "This provider's address has changed since the model was tested. Choose the model again in Settings, under AI models.";
/// Another model answered.
pub const ANOTHER_MODEL: &str = "The provider answered with another model than the one you tested. Choose the model again in Settings, under AI models.";
/// The choice changed during a run.
pub const CHANGED: &str = "The AI for trading was changed while the agent was at work. Start the agent again to use the new one.";
/// The settings file is broken.
pub const UNREADABLE_SETTINGS: &str = "FlintTrade couldn't read your AI settings.";
/// Studio does not have it loaded.
pub const NOT_LOADED: &str = "This model is not loaded in Unsloth Studio.";
/// No connection.
pub const NOT_REACHED: &str =
    "FlintTrade couldn't reach it. Check the connection, the address and that it is running.";
/// It took too long.
pub const TOO_SLOW: &str = "It didn't answer in time.";
/// A wrong key.
pub const KEY_REFUSED: &str = "It refused the key.";
/// Nothing left to spend.
pub const NO_CREDIT: &str = "The account has no credit left, or reached its spending limit.";
/// The name is wrong.
pub const NO_SUCH_MODEL: &str = "It has no model of this name for your key.";
/// It can't hold to a form.
pub const NOT_ABLE: &str = "This model can't answer in the form FlintTrade needs. Choose another.";
/// Too many questions.
pub const BUSY: &str = "It is busy, or had too many questions at once.";
/// A filter.
pub const REFUSED: &str = "The model refused to answer.";
/// Half an answer.
pub const CUT: &str = "The answer was cut short.";
/// Not an answer.
pub const UNREADABLE: &str = "The answer couldn't be read.";

// What the providers' rules say about an AI that trades.
/// `OpenAI`, Claude and Gemini.
pub const RULES_REVIEW: &str =
    "Its rules ask for a person's review of important decisions about money.";
/// Grok.
pub const RULES_PROHIBIT: &str = "Its rules don't allow automated decisions with high stakes for a person, and name safety, legal and material rights.";
/// `OpenRouter`.
pub const RULES_OF_MAKER: &str = "The rules of each model's own maker apply, and it asks you to add human review that fits the use.";
/// An unknown one.
pub const RULES_NOT_KNOWN: &str =
    "FlintTrade has not read this provider's rules. Read them before you let it trade.";

// The page.
/// Its name.
pub const TITLE: &str = "AI models";
/// Under it.
pub const ABOUT: &str = "FlintTrade has no AI of its own. Use a model on your computer, or a provider where you have an account. You choose the AI for each job here, and no AI can change it.";
/// While it is read.
pub const READING: &str = "Reading your AI models";
/// The engine has no such part.
pub const NOT_THERE: &str = "This engine has no AI models page. Update FlintTrade.";
/// An act's answer was lost.
pub const UNKNOWN: &str = "The engine didn't answer. Press Refresh to see how it stands now.";
/// Reads it again.
pub const REFRESH: &str = "Refresh";
/// Leaves a form.
pub const CANCEL: &str = "Cancel";

// The jobs.
/// The chooser's job.
pub const CHOOSER: &str = "AI for trading";
/// What it does.
pub const CHOOSER_ABOUT: &str = "It answers buy, sell or wait for the agent. With no answer, the agent opens nothing new. Its stop-losses, targets and your Stop button never wait for an AI.";
/// What it is sent.
pub const CHOOSER_SENT: &str = "It is sent the shares the agent watches, their recent prices, what the agent holds, your plan for it and the notes you let your AIs remember. It is never sent your name, your broker or any key.";
/// The reader's job.
pub const READER: &str = "AI for the morning's news";
/// What it does.
pub const READER_ABOUT: &str = "It reads the news and events of the day for your brief. The news comes from Upstox, whose terms don't say it may go to another company, so this AI has to run on your own computer or network.";
/// The helper's job.
pub const HELPER: &str = "AI that helps you";
/// What it does.
pub const HELPER_ABOUT: &str = "It coaches you in the Journal and answers questions from your documents in Learn, only when you ask. You see everything it would be sent, and where it goes, before you send it.";
/// None was chosen.
pub const BY_STUDIO: &str = "The model loaded in Unsloth Studio";
/// Chooses one.
pub const CHOOSE: &str = "Choose a model";
/// Chooses another.
pub const CHANGE: &str = "Change";
/// Back to Studio.
pub const USE_STUDIO: &str = "Use Unsloth Studio's loaded model";
/// Opens its window.
pub const OPEN_STUDIO: &str = "Open Unsloth Studio";
/// A job's model.
pub const MODEL: &str = "Model";
/// Its provider.
pub const PROVIDER: &str = "Provider";
/// Its test.
pub const TESTED: &str = "Tested";
/// How it stands.
pub const STATE: &str = "Now";
/// The accepting button.
pub const ACCEPT: &str = "I have read its rules. Let it trade";
/// How it stands until then.
pub const WAITS: &str = "Waits for your yes, below.";
/// Opens the provider's rules.
pub const OPEN_RULES: &str = "Read its rules";
/// Under the warning.
pub const WARNING_MEANS: &str = "The agent trades without a person looking at each order. If the provider decides that breaks its rules, it can close your account with it. Your limits in FlintTrade stay the same.";
/// After accepting.
pub const ACCEPTED: &str = "Accepted. The agent can use it.";

// Choosing a model.
/// The heading over the providers to choose from.
pub const WHOSE: &str = "Where does it run?";
/// Beside them.
pub const WHOSE_DETAIL: &str = "Connect a provider first to see it here.";
/// While the list is read.
pub const LISTING: &str = "Asking for its models";
/// No models.
pub const NO_MODELS: &str = "It listed no models. Type the model's exact name.";
/// The box that narrows the list.
pub const FIND: &str = "Find a model, or type its exact name";
/// The list's press.
pub const TEST: &str = "Test and use";
/// Uses the typed name.
pub const TEST_TYPED: &str = "Test and use this name";
/// Under the list, for a model at the user's own place.
pub const TEST_DETAIL: &str = "FlintTrade asks one short question and times the answer.";
/// Under a company's list.
pub const TEST_DETAIL_CLOUD: &str = "FlintTrade asks one short question and times the answer. Your provider may charge you for it, and for every answer after that.";
/// While a model is tested.
pub const TESTING: &str =
    "Testing it. A model on your own computer can take a few minutes to load.";
/// The test passed.
pub const CHOSEN: &str = "It answered, and has the job now.";
/// Back to Studio, done.
pub const BACK_TO_STUDIO: &str = "Unsloth Studio's loaded model has the job now.";
/// How it runs here.
pub const ON_THIS_COMPUTER: &str = "On this computer";

// The providers.
/// The heading.
pub const PROVIDERS: &str = "Providers";
/// Under it.
pub const PROVIDERS_ABOUT: &str = "Your key is encrypted in FlintTrade's vault on this computer. It is sent only to its own provider and never shown again.";
/// Connects one.
pub const CONNECT: &str = "Connect";
/// Leaves one.
pub const DISCONNECT: &str = "Disconnect";
/// While connecting.
pub const CONNECTING: &str = "Checking it with the provider";
/// Connected.
pub const CONNECTED: &str = "Connected";
/// Not connected.
pub const NOT_YET: &str = "Not connected";
/// Not to be used.
pub const CLOSED: &str = "Not available";
/// Done.
pub const NOW_CONNECTED: &str = "Connected. Now choose a model for a job.";
/// Done.
pub const NOW_DISCONNECTED: &str = "Disconnected. FlintTrade no longer has its key.";
/// The key's box.
pub const KEY: &str = "API key";
/// The key's box where it may stay empty.
pub const KEY_IF_ANY: &str = "API key, if it has one";
/// Under it.
pub const KEY_DETAIL: &str =
    "Make a key on the provider's own site, with a spending limit if it offers one.";
/// The address's box.
pub const ADDRESS: &str = "Address";
/// Its hint for a server of the user's own.
pub const ADDRESS_OWN: &str = "http://127.0.0.1:11434/v1";
/// Its hint for a company.
pub const ADDRESS_CLOUD: &str = "https://api.example.com/v1";
/// Under it, for a server of the user's own.
pub const OWN_DETAIL: &str = "Ollama usually answers at http://127.0.0.1:11434/v1, LM Studio at http://127.0.0.1:1234/v1 and llama.cpp at http://127.0.0.1:8080/v1.";
/// Under it, for a company.
pub const OTHER_DETAIL: &str = "Any provider that speaks the OpenAI way. Its address is in its own guide and usually ends in /v1.";

// This computer.
/// The heading.
pub const COMPUTER: &str = "What this computer can run";
/// Its processor.
pub const PROCESSOR: &str = "Processor";
/// Its memory.
pub const MEMORY: &str = "Memory";
/// Its card.
pub const CARD: &str = "Graphics card";
/// No card.
pub const NO_CARD: &str = "None found";
/// The processor's graphics use the main memory.
pub const SHARED: &str = "Shares the main memory";
/// Its disk.
pub const DISK: &str = "Free disk space";
/// The sizes' heading.
pub const SIZE: &str = "Model size";
/// What a size needs.
pub const NEEDS: &str = "Memory it needs";
/// How it would run.
pub const RUNS: &str = "On this computer";
/// Under the sizes.
pub const SIZES_DETAIL: &str = "The size is in a model's name, such as 8B. These are estimates for the usual 4-bit files. The test of a model is what counts.";
/// A weak computer.
pub const WEAK: &str = "Larger models will be slow here or won't run. A cloud provider or a small model, up to about 4B, suits this computer better.";

/// How a model would run.
#[must_use]
pub fn fit(code: Option<&str>) -> &'static str {
    match code {
        Some("well") => "Runs well",
        Some("slowly") => "Runs slowly",
        Some("not") => "Does not fit",
        _ => "Not known",
    }
}

/// Bytes as GB, the way computers and files are sold: whole above ten.
#[must_use]
pub fn gb(bytes: u64) -> String {
    let tenths = bytes / (1 << 20) * 10 / 1024;
    if tenths >= 100 {
        format!("{} GB", tenths / 10)
    } else {
        format!("{}.{} GB", tenths / 10, tenths % 10)
    }
}

/// A processor and its cores.
#[must_use]
pub fn cores(processor: &str, count: u32) -> String {
    let cores = if count == 1 { "core" } else { "cores" };
    if processor.is_empty() {
        format!("{count} {cores}")
    } else {
        format!("{processor}, {count} {cores}")
    }
}

/// A model and whose it is.
#[must_use]
pub fn model_at(model: &str, provider: &str) -> String {
    format!("{model} at {provider}")
}

/// How long its test took.
#[must_use]
pub fn answered_in(millis: u64, at: Option<&str>) -> String {
    let tenths = millis.div_ceil(100);
    let took = format!("Answered in {}.{} s", tenths / 10, tenths % 10);
    at.map_or_else(|| took.clone(), |at| format!("{took}, {at}"))
}

/// What is left of a key's own limit.
#[must_use]
pub fn remaining(dollars: f64) -> String {
    format!("This key has ${dollars:.2} of its spending limit left.")
}

/// The heading while one is chosen.
#[must_use]
pub fn choosing(job: &str) -> String {
    format!("Choose the {job}")
}

/// The heading while one is connected.
#[must_use]
pub fn connecting(provider: &str) -> String {
    format!("Connect {provider}")
}

/// How much of a long list is shown.
#[must_use]
pub fn shown_of(shown: usize, all: usize) -> String {
    format!("Showing {shown} of {all}. Type part of a name to find the others.")
}

/// The day the rules were read.
#[must_use]
pub fn rules_read(day: &str) -> String {
    format!("FlintTrade's makers read them on {day}. They may have changed since.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_and_times_read_plainly() {
        assert_eq!(super::gb(16 << 30), "16 GB");
        assert_eq!(super::gb(5_368_709_120 + (1 << 29)), "5.5 GB");
        assert_eq!(super::gb(0), "0.0 GB");
        assert_eq!(super::answered_in(3_210, None), "Answered in 3.3 s");
        assert_eq!(
            super::remaining(4.5),
            "This key has $4.50 of its spending limit left."
        );
    }
}
