//! A sealed box for programs FlintTrade did not write.
//!
//! [`Sandbox`] runs one WebAssembly program with Wasmtime. The program gets
//! its arguments, its input and, when asked for, one folder it can only read:
//! its own library. It has no other file, no network, no way to start a
//! program, and nothing of this computer's environment. Its time, memory,
//! output and open files are limited, and whatever it does ends only itself.
//!
//! The box doesn't judge what a program says. An answer is a request like any
//! other and passes the same checks as one typed by hand.

mod kept;

use std::{
    path::{Path, PathBuf},
    pin::pin,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use tokio::time::{Instant, timeout_at};
use wasmtime::{
    Cache, CacheConfig, Caller, Config, Engine, Extern, InstancePre, Linker, Module, Store,
    StoreLimits, StoreLimitsBuilder,
};
use wasmtime_wasi::{
    FsPerms, I32Exit, WasiCtxBuilder, WasiView,
    p1::{WasiP1Ctx, add_to_linker_async},
    p2::pipe::MemoryInputPipe,
};

use kept::Kept;

/// Where the program finds its library.
pub const LIBRARY: &str = "/usr/local/lib";

/// How often a program that is computing lets its clock be looked at.
const TICK: Duration = Duration::from_millis(10);

/// The program's own stack, and the room the calls it makes need on top.
const STACK_BYTES: usize = 8 << 20;
const STACK_ROOM_BYTES: usize = 2 << 20;

/// Enough for a large interpreter's functions and small enough not to matter.
const MOST_TABLE_ENTRIES: usize = 200_000;

/// What the program hears when nobody is there to answer.
const NOBODY: i32 = -1;

/// What it hears when its question was refused or made no sense.
const REFUSED: i32 = -2;

/// The longest question a program may ask. An answer is as long as the caller
/// makes it.
const MOST_QUESTION_BYTES: usize = 4 << 20;

/// What one run may use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// For the whole run, or from one answer to the next question.
    pub time: Duration,
    pub memory_bytes: usize,
    /// For its output and its errors, each.
    pub output_bytes: usize,
    /// Files and folders open at once, with a few for the box itself.
    pub open_things: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(60),
            memory_bytes: 1 << 30,
            output_bytes: 8 << 20,
            open_things: 64,
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// By itself, with this code. Zero means it went well.
    Finished(i32),
    OutOfTime,
    TooMuchOutput,
    /// It crashed, or asked for something in a way that is not allowed.
    Broke(String),
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub ended: Ended,
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the program can't be loaded: {0}")]
    Program(String),
    #[error("the folder for compiled programs can't be used: {0}")]
    Cache(String),
}

struct State {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
    line: Option<Line>,
    being_answered: bool,
}

/// What a run is given.
#[derive(Clone, Copy)]
struct Given<'a> {
    args: &'a [&'a str],
    input: &'a [u8],
    limits: Limits,
    output: &'a Kept,
    errors: &'a Kept,
}

/// The program's side of a conversation.
struct Line {
    questions: Sender<Vec<u8>>,
    answers: Receiver<Option<Vec<u8>>>,
    /// Moved on after every answer.
    until: Arc<Mutex<Instant>>,
    time: Duration,
}

/// One program, compiled and ready to run many times. Every run starts
/// afresh: nothing one run did is there for the next.
pub struct Sandbox {
    engine: Engine,
    program: InstancePre<State>,
    library: Option<PathBuf>,
}

impl Sandbox {
    /// Compiles `program`. A large one takes a while, so `cache` names a
    /// folder to keep the result in; only the user should be able to write
    /// there, because what it holds is run as it is.
    ///
    /// # Errors
    ///
    /// When `program` is not WebAssembly, or wants more than the box has.
    pub fn new(program: &[u8], cache: Option<&Path>) -> Result<Self, Error> {
        let mut config = Config::new();
        config
            .wasm_gc(false)
            .wasm_memory64(false)
            .epoch_interruption(true)
            .max_wasm_stack(STACK_BYTES)
            .async_stack_size(STACK_BYTES + STACK_ROOM_BYTES);
        if let Some(folder) = cache {
            let mut kept = CacheConfig::new();
            kept.with_directory(folder);
            let cache = Cache::new(kept).map_err(|error| Error::Cache(error.to_string()))?;
            config.cache(Some(cache));
        }
        let engine = Engine::new(&config).map_err(program_error)?;
        let module = Module::new(&engine, program).map_err(program_error)?;
        let mut linker: Linker<State> = Linker::new(&engine);
        add_to_linker_async(&mut linker, |state| &mut state.wasi).map_err(program_error)?;
        linker
            .func_wrap_async("host", "call", |caller, place: (i32, i32, i32, i32)| {
                Box::new(ask(caller, place))
            })
            .map_err(program_error)?;
        let program = linker.instantiate_pre(&module).map_err(program_error)?;
        Ok(Self {
            engine,
            program,
            library: None,
        })
    }

    /// Lets the program read this folder, at [`LIBRARY`].
    #[must_use]
    pub fn with_library(mut self, folder: &Path) -> Self {
        self.library = Some(folder.to_owned());
        self
    }

    /// Runs the program once, to its end or its limits. The first of `args`
    /// is the program's own name.
    pub fn run(&self, args: &[&str], input: &[u8], limits: Limits) -> Outcome {
        self.go(args, input, limits, None::<fn(&[u8]) -> Option<Vec<u8>>>)
    }

    /// Runs the program and answers what it asks. `answer` runs on the
    /// caller's thread, may take as long as it likes, and refuses with
    /// `None`. A question is whatever the program made up: read it as such.
    pub fn converse(
        &self,
        args: &[&str],
        input: &[u8],
        limits: Limits,
        answer: impl FnMut(&[u8]) -> Option<Vec<u8>>,
    ) -> Outcome {
        self.go(args, input, limits, Some(answer))
    }

    fn go(
        &self,
        args: &[&str],
        input: &[u8],
        limits: Limits,
        answer: Option<impl FnMut(&[u8]) -> Option<Vec<u8>>>,
    ) -> Outcome {
        let output = Kept::new(limits.output_bytes);
        let errors = Kept::new(limits.output_bytes);
        // A thread of its own, so the caller may be inside a runtime.
        let ended = std::thread::scope(|scope| {
            let (stop, stopped) = channel::<()>();
            scope.spawn(move || {
                while stopped.recv_timeout(TICK) == Err(RecvTimeoutError::Timeout) {
                    self.engine.increment_epoch();
                }
            });
            let until = Arc::new(Mutex::new(Instant::now() + limits.time));
            let (questions, asked) = channel();
            let (answers, heard) = channel();
            let line = answer.is_some().then(|| Line {
                questions,
                answers: heard,
                until: Arc::clone(&until),
                time: limits.time,
            });
            let given = Given {
                args,
                input,
                limits,
                output: &output,
                errors: &errors,
            };
            let run = scope.spawn(move || self.run_here(given, line, &until));
            if let Some(mut answer) = answer {
                // Ends when the run does, which drops its side.
                for question in asked {
                    if answers.send(answer(&question)).is_err() {
                        break;
                    }
                }
            }
            let ended = run
                .join()
                .unwrap_or_else(|_| Ended::Broke("the box itself stopped".to_owned()));
            drop(stop);
            ended
        });
        let ended = if output.overran() || errors.overran() {
            Ended::TooMuchOutput
        } else {
            ended
        };
        Outcome {
            ended,
            output: output.take(),
            errors: errors.take(),
        }
    }

    fn run_here(&self, given: Given<'_>, line: Option<Line>, until: &Mutex<Instant>) -> Ended {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => return Ended::Broke(error.to_string()),
        };
        let ended = runtime.block_on(async {
            let mut run = pin!(self.start(given, line));
            loop {
                let end = *lock(until);
                match timeout_at(end, &mut run).await {
                    Err(_) if *lock(until) > end => {}
                    ended => break ended,
                }
            }
        });
        // A file read the program left behind must not hold the caller.
        runtime.shutdown_background();
        match ended {
            Err(_) => Ended::OutOfTime,
            Ok(Ok(code)) => Ended::Finished(code),
            Ok(Err(error)) => match error.downcast_ref::<I32Exit>() {
                Some(exit) => Ended::Finished(exit.0),
                None => Ended::Broke(error.root_cause().to_string()),
            },
        }
    }

    async fn start(&self, given: Given<'_>, line: Option<Line>) -> wasmtime::Result<i32> {
        let mut wasi = WasiCtxBuilder::new();
        wasi.args(given.args)
            .env("TMPDIR", "/tmp")
            .env("PYTHONTZPATH", "")
            .stdin(MemoryInputPipe::new(given.input.to_vec()))
            .stdout(given.output.clone())
            .stderr(given.errors.clone());
        if let Some(folder) = &self.library {
            wasi.preopened_dir(folder, LIBRARY, FsPerms::ReadOnly)?;
        }
        let mut wasi = wasi.build_p1();
        wasi.ctx().table.set_max_capacity(given.limits.open_things);
        let state = State {
            wasi,
            limits: StoreLimitsBuilder::new()
                .memory_size(given.limits.memory_bytes)
                .table_elements(MOST_TABLE_ENTRIES)
                .instances(1)
                .memories(1)
                .tables(8)
                .build(),
            line,
            being_answered: false,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_async_yield_and_update(1);

        let instance = self.program.instantiate_async(&mut store).await?;
        if let Ok(ready) = instance.get_typed_func::<(), ()>(&mut store, "_initialize") {
            ready.call_async(&mut store, ()).await?;
        }
        if let Ok(run) = instance.get_typed_func::<(), i32>(&mut store, "run") {
            return run.call_async(&mut store, ()).await;
        }
        let start = instance.get_typed_func::<(), ()>(&mut store, "_start")?;
        start.call_async(&mut store, ()).await?;
        Ok(0)
    }
}

fn lock(until: &Mutex<Instant>) -> std::sync::MutexGuard<'_, Instant> {
    until.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Passes on the question at `question`, `length` bytes long, and puts the
/// answer where the program's own `host_alloc` says, with its place at
/// `answer_at` and its length at `length_at`.
async fn ask(
    mut caller: Caller<'_, State>,
    (question, length, answer_at, length_at): (i32, i32, i32, i32),
) -> wasmtime::Result<i32> {
    // Its `host_alloc` runs below and could ask as well.
    if caller.data().being_answered {
        return Ok(REFUSED);
    }
    let Some(mut line) = caller.data_mut().line.take() else {
        return Ok(NOBODY);
    };
    caller.data_mut().being_answered = true;
    let heard = answer(
        &mut caller,
        &mut line,
        question,
        length,
        answer_at,
        length_at,
    )
    .await;
    caller.data_mut().being_answered = false;
    caller.data_mut().line = Some(line);
    Ok(heard?.map_or(REFUSED, |()| 0))
}

async fn answer(
    caller: &mut Caller<'_, State>,
    line: &mut Line,
    question: i32,
    length: i32,
    answer_at: i32,
    length_at: i32,
) -> wasmtime::Result<Option<()>> {
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
        return Ok(None);
    };
    let Some(Extern::Func(alloc)) = caller.get_export("host_alloc") else {
        return Ok(None);
    };
    let Ok(alloc) = alloc.typed::<i32, i32>(&caller) else {
        return Ok(None);
    };
    let length = place(length);
    if length > MOST_QUESTION_BYTES {
        return Ok(None);
    }
    let start = place(question);
    let Some(question) = memory
        .data(&caller)
        .get(start..start.saturating_add(length))
    else {
        return Ok(None);
    };
    let question = question.to_vec();
    if line.questions.send(question).is_err() {
        return Ok(None);
    }
    // This blocks the thread, so the clock below is not looked at meanwhile.
    let heard = line.answers.recv().ok().flatten();
    *lock(&line.until) = Instant::now() + line.time;
    let Some(heard) = heard else {
        return Ok(None);
    };
    let Ok(size) = i32::try_from(heard.len()) else {
        return Ok(None);
    };
    let at = alloc.call_async(&mut *caller, size).await?;
    if at == 0 {
        return Ok(None);
    }
    let written = memory.write(&mut *caller, place(at), &heard).is_ok()
        && memory
            .write(&mut *caller, place(answer_at), &at.to_le_bytes())
            .is_ok()
        && memory
            .write(&mut *caller, place(length_at), &size.to_le_bytes())
            .is_ok();
    Ok(written.then_some(()))
}

/// An address or length as the program means it, never below zero.
fn place(value: i32) -> usize {
    value.cast_unsigned() as usize
}

fn program_error(error: wasmtime::Error) -> Error {
    Error::Program(error.root_cause().to_string())
}
