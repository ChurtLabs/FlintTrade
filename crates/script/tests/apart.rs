//! Tests in a process of their own. Small programs stand in for Python.

use std::{
    fs,
    io::Write as _,
    process::Command,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_script::{ApartError, Download, How, Python, Setup, Tested, Times, test_apart};
use flinttrade_strategy::orders::Candle;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

const ALWAYS: &str = r#"(func (export "_start") (loop $again (br $again)))"#;

/// Says how many bytes of environment and arguments it has.
const ENVIRONMENT: &str = r#"
  (func (export "_start")
    (drop (call $environ_sizes_get (i32.const 0) (i32.const 4)))
    (i32.store8 (i32.const 100) (i32.add (i32.const 48) (i32.load (i32.const 0))))
    (i32.store (i32.const 8) (i32.const 100))
    (i32.store (i32.const 12) (i32.const 1))
    (drop (call $fd_write (i32.const 1) (i32.const 8) (i32.const 1) (i32.const 16))))"#;

fn installed(program: &str) -> (TempDir, Python) {
    let text = format!(
        r#"(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get" (func $environ_sizes_get (param i32 i32) (result i32)))
  (memory (export "memory") 1) {program})"#
    );
    let program = wat::parse_str(text).expect("the test program");
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in [("python.wasm", &program[..]), ("python-stdlib.zip", b"")] {
        zip.start_file(
            format!("wasi_python/artifacts/{name}"),
            SimpleFileOptions::default(),
        )
        .expect("a member");
        zip.write_all(bytes).expect("written");
    }
    let bytes = zip.finish().expect("a zip").into_inner();
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("download");
    fs::write(&file, &bytes).expect("written");
    let download = Download {
        url: "https://example.com/python",
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(&bytes).into(),
    };
    let empty = folder.path().join("empty");
    let none = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let none = none.finish().expect("a zip").into_inner();
    fs::write(&empty, &none).expect("written");
    let other = Download {
        url: "https://example.com/none",
        bytes: none.len() as u64,
        sha256: Sha256::digest(&none).into(),
    };
    let python = Python::new(&folder.path().join("python"), [download, other]);
    python.install([&file, &empty]).expect("installed");
    (folder, python)
}

fn run(python: &Python, times: Times, stop: &AtomicBool) -> Result<Tested, ApartError> {
    let price = Decimal::ONE_HUNDRED;
    let candle = Candle {
        open_time: IstDateTime::from_unix_millis(1_797_824_700_000).expect("a time"),
        close_time: IstDateTime::from_unix_millis(1_797_825_000_000).expect("a time"),
        open: price,
        high: price,
        low: price,
        close: price,
        volume: price,
    };
    let setup = Setup {
        symbol: "SBIN",
        exchange: "NSE",
        minutes: 5,
        candles: &[candle],
        from: 0,
        others: &[],
    };
    let program = Command::new(env!("CARGO_BIN_EXE_flinttrade-script"));
    let done = AtomicUsize::new(0);
    test_apart(program, python, "", &setup, times, stop, &done)
}

#[cfg(unix)]
#[test]
fn it_says_how_far_it_is_before_the_result() {
    let (_folder, python) = installed(ALWAYS);
    let mut program = Command::new("/bin/sh");
    let answer =
        r#"{"Ok":{"how":"finished","orders":[],"updates":[],"notes":[],"said":"","errors":""}}"#;
    program.args(["-c", &format!("printf '   '; sleep 1; printf '  {answer}'")]);
    let setup = Setup {
        symbol: "SBIN",
        exchange: "NSE",
        minutes: 5,
        candles: &[],
        from: 0,
        others: &[],
    };
    let (stop, done) = (AtomicBool::new(false), AtomicUsize::new(0));
    let tested = thread::scope(|scope| {
        let test = scope
            .spawn(|| test_apart(program, &python, "", &setup, Times::default(), &stop, &done));
        thread::sleep(Duration::from_millis(600));
        assert_eq!(done.load(Ordering::Relaxed), 3);
        test.join().expect("the test")
    });
    assert_eq!(tested.expect("a result").how, How::Finished);
    assert_eq!(done.load(Ordering::Relaxed), 5);
}

#[test]
fn it_gives_the_result_and_the_process_has_no_environment() {
    let (_folder, python) = installed(ENVIRONMENT);
    let tested = run(&python, Times::default(), &AtomicBool::new(false)).expect("a result");
    assert_eq!(tested.how, How::Finished);
    // The box's own two and nothing else.
    assert_eq!(tested.said, "2");
}

#[test]
fn it_is_ended_when_told_to_and_when_the_time_is_up() {
    let (_folder, python) = installed(ALWAYS);
    let started = Instant::now();
    let stop = AtomicBool::new(false);
    let ended = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(300));
            stop.store(true, Ordering::Relaxed);
        });
        run(&python, Times::default(), &stop)
    });
    assert!(matches!(ended, Err(ApartError::Stopped)), "{ended:?}");

    let brief = Times {
        whole: Duration::from_millis(300),
        ..Times::default()
    };
    let ended = run(&python, brief, &AtomicBool::new(false));
    assert!(matches!(ended, Err(ApartError::TooSlow)), "{ended:?}");
    assert!(started.elapsed() < Duration::from_secs(20));

    let brief = Times {
        candle: Duration::from_millis(300),
        ..Times::default()
    };
    let ended = run(&python, brief, &AtomicBool::new(false)).expect("a result");
    assert_eq!(ended.how, How::TooSlow);
}

#[test]
fn what_is_missing_or_broken_is_said() {
    let (_folder, python) = installed(ALWAYS);
    fs::write(python.folder().join("python.wasm"), b"nonsense").expect("written");
    let stop = AtomicBool::new(false);
    let ended = run(&python, Times::default(), &stop);
    assert!(
        matches!(&ended, Err(ApartError::NoResult(why)) if why.contains("can't be loaded")),
        "{ended:?}"
    );
    python.remove().expect("removed");
    let ended = run(&python, Times::default(), &stop);
    assert!(matches!(ended, Err(ApartError::NotInstalled)));
}
