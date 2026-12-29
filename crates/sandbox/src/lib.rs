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
    sync::mpsc::{RecvTimeoutError, channel},
    time::Duration,
};

use wasmtime::{
    Cache, CacheConfig, Config, Engine, InstancePre, Linker, Module, Store, StoreLimits,
    StoreLimitsBuilder,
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

/// What the program hears when it asks this computer for something: nobody
/// answers here.
const NO_ANSWER: i32 = -1;

/// What one run may use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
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
            .func_wrap("host", "call", |_: i32, _: i32, _: i32, _: i32| NO_ANSWER)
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
            let run = scope.spawn(|| self.run_here(args, input, limits, &output, &errors));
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

    fn run_here(
        &self,
        args: &[&str],
        input: &[u8],
        limits: Limits,
        output: &Kept,
        errors: &Kept,
    ) -> Ended {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => return Ended::Broke(error.to_string()),
        };
        let ended = runtime.block_on(async {
            tokio::time::timeout(limits.time, self.start(args, input, limits, output, errors)).await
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

    async fn start(
        &self,
        args: &[&str],
        input: &[u8],
        limits: Limits,
        output: &Kept,
        errors: &Kept,
    ) -> wasmtime::Result<i32> {
        let mut wasi = WasiCtxBuilder::new();
        wasi.args(args)
            .env("TMPDIR", "/tmp")
            .env("PYTHONTZPATH", "")
            .stdin(MemoryInputPipe::new(input.to_vec()))
            .stdout(output.clone())
            .stderr(errors.clone());
        if let Some(folder) = &self.library {
            wasi.preopened_dir(folder, LIBRARY, FsPerms::ReadOnly)?;
        }
        let mut wasi = wasi.build_p1();
        wasi.ctx().table.set_max_capacity(limits.open_things);
        let state = State {
            wasi,
            limits: StoreLimitsBuilder::new()
                .memory_size(limits.memory_bytes)
                .table_elements(MOST_TABLE_ENTRIES)
                .instances(1)
                .memories(1)
                .tables(8)
                .build(),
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

fn program_error(error: wasmtime::Error) -> Error {
    Error::Program(error.root_cause().to_string())
}
