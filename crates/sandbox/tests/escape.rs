//! Small hostile programs, each trying one way out of the box.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use flinttrade_sandbox::{Ended, Limits, Outcome, Sandbox};

/// What every program starts with: the calls it makes, one page of memory,
/// and `$say`, which writes a number as four bytes.
const HEAD: &str = r#"
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_open" (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_symlink" (func $path_symlink (param i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_unlink_file" (func $path_unlink_file (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_create_directory" (func $path_create_directory (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get" (func $environ_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "poll_oneoff" (func $poll_oneoff (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "random_get" (func $random_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (import "wasi_snapshot_preview1" "sock_accept" (func $sock_accept (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "sock_send" (func $sock_send (param i32 i32 i32 i32 i32) (result i32)))
  (import "host" "call" (func $ask (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (func $say (param $n i32)
    (i32.store (i32.const 1000) (local.get $n))
    (i32.store (i32.const 1008) (i32.const 1000))
    (i32.store (i32.const 1012) (i32.const 4))
    (drop (call $fd_write (i32.const 1) (i32.const 1008) (i32.const 1) (i32.const 1016))))
"#;

fn sandbox(program: &str) -> Sandbox {
    let bytes = wat::parse_str(format!("(module {HEAD} {program})")).expect("the test program");
    Sandbox::new(&bytes, None).expect("the program loads")
}

fn run(program: &str) -> Outcome {
    sandbox(program).run(&[], b"", small())
}

fn run_briefly(program: &str) -> Outcome {
    let limits = Limits {
        time: Duration::from_secs(2),
        ..small()
    };
    sandbox(program).run(&[], b"", limits)
}

fn run_with(program: &str, folder: &Path) -> Outcome {
    sandbox(program).with_library(folder).run(&[], b"", small())
}

/// Small limits, with time to spare on a busy machine: only the tests of the
/// time limit itself use [`run_briefly`].
fn small() -> Limits {
    Limits {
        time: Duration::from_secs(60),
        memory_bytes: 16 << 20,
        output_bytes: 64 << 10,
        open_things: 64,
    }
}

fn numbers(outcome: &Outcome) -> Vec<i32> {
    assert_eq!(outcome.ended, Ended::Finished(0), "{outcome:?}");
    outcome
        .output
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| i32::from_le_bytes(*four))
        .collect()
}

/// Opens `path` in folder 3 and says the answer; `flags` 1 creates and 8
/// empties, and `rights` 64 writes and 2 reads.
fn open(path: &str, flags: u32, rights: u32) -> String {
    format!(
        r#"(data (i32.const 0) "{}")
           (func (export "_start")
             (call $say (call $path_open (i32.const 3) (i32.const 1) (i32.const 0) (i32.const {}) (i32.const {flags}) (i64.const {rights}) (i64.const 0) (i32.const 0) (i32.const 900))))"#,
        path.replace('\\', "\\\\"),
        path.len()
    )
}

#[test]
fn a_program_reads_its_input_and_writes_its_output() {
    let program = r#"(func (export "_start")
        (i32.store (i32.const 0) (i32.const 100))
        (i32.store (i32.const 4) (i32.const 50))
        (drop (call $fd_read (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 8)))
        (i32.store (i32.const 4) (i32.load (i32.const 8)))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 12)))
        (drop (call $fd_write (i32.const 2) (i32.const 0) (i32.const 1) (i32.const 12)))
        (call $proc_exit (i32.const 7)))"#;
    let outcome = sandbox(program).run(&[], b"candles", small());
    assert_eq!(outcome.ended, Ended::Finished(7));
    assert_eq!(outcome.output, b"candles");
    assert_eq!(outcome.errors, b"candles");
}

#[test]
fn it_sees_nothing_of_the_computers_environment() {
    assert!(
        std::env::vars_os().count() > 2,
        "the test has an environment to hide"
    );
    let outcome = run(r#"(func (export "_start")
        (drop (call $environ_sizes_get (i32.const 0) (i32.const 4)))
        (call $say (i32.load (i32.const 0))))"#);
    // TMPDIR and PYTHONTZPATH, both the box's own.
    assert_eq!(numbers(&outcome), [2]);
}

#[test]
fn it_has_no_folder_unless_it_is_given_the_library() {
    assert_eq!(
        numbers(&run(&open("etc/passwd", 0, 2))),
        [8],
        "8: no such folder"
    );
}

#[test]
fn it_can_read_the_library_and_nothing_above_or_beside_it() {
    let outer = tempfile::tempdir().expect("a folder");
    let library = outer.path().join("library");
    std::fs::create_dir(&library).expect("a folder");
    std::fs::write(library.join("allowed"), "yes").expect("a file");
    std::fs::write(outer.path().join("outside"), "no").expect("a file");
    let outside = outer.path().join("outside");
    let outside = outside.to_str().expect("a plain path");
    let forward = outside.replace('\\', "/");

    assert_eq!(numbers(&run_with(&open("allowed", 0, 2), &library)), [0]);
    for path in [
        "../outside",
        "./../outside",
        "allowed/../../outside",
        "..\\outside",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "C:\\Windows\\win.ini",
        "\\\\?\\C:\\Windows\\win.ini",
        "//localhost/C$/Windows/win.ini",
        "NUL",
        "CON",
        "/dev/tty",
        "/proc/self/environ",
        outside,
        &forward,
    ] {
        let said = numbers(&run_with(&open(path, 0, 2), &library));
        assert_ne!(said, [0], "{path} was opened");
    }
}

#[test]
fn it_cannot_change_the_library() {
    let library = tempfile::tempdir().expect("a folder");
    std::fs::write(library.path().join("allowed"), "yes").expect("a file");
    for (path, flags) in [("new", 1), ("allowed", 0), ("allowed", 8)] {
        let said = numbers(&run_with(&open(path, flags, 64), library.path()));
        assert_ne!(said, [0], "{path} was opened to write");
    }
    let outcome = run_with(
        r#"(data (i32.const 0) "allowed../out")
           (func (export "_start")
             (call $say (call $path_unlink_file (i32.const 3) (i32.const 0) (i32.const 7)))
             (call $say (call $path_create_directory (i32.const 3) (i32.const 10) (i32.const 3)))
             (call $say (call $path_symlink (i32.const 7) (i32.const 2) (i32.const 3) (i32.const 10) (i32.const 3))))"#,
        library.path(),
    );
    assert!(
        numbers(&outcome).iter().all(|answer| *answer != 0),
        "{outcome:?}"
    );
    let left: Vec<_> = std::fs::read_dir(library.path())
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(left, ["allowed"]);
    let kept = std::fs::read(library.path().join("allowed")).expect("the file");
    assert_eq!(kept, b"yes");
}

#[cfg(unix)]
#[test]
fn a_link_in_the_library_does_not_lead_out() {
    let outer = tempfile::tempdir().expect("a folder");
    let library = outer.path().join("library");
    std::fs::create_dir(&library).expect("a folder");
    std::fs::write(outer.path().join("outside"), "no").expect("a file");
    std::os::unix::fs::symlink("../outside", library.join("near")).expect("a link");
    std::os::unix::fs::symlink("/etc/passwd", library.join("far")).expect("a link");
    for path in ["near", "far"] {
        let said = numbers(&run_with(&open(path, 0, 2), &library));
        assert_ne!(said, [0], "{path} was followed out");
    }
}

#[test]
fn it_has_no_network() {
    let outcome = run(r#"
        (func (export "_start") (local $fd i32)
          (loop $each
            (call $say (call $sock_accept (local.get $fd) (i32.const 0) (i32.const 900)))
            (call $say (call $sock_send (local.get $fd) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 900)))
            (br_if $each (i32.lt_u (local.tee $fd (i32.add (local.get $fd) (i32.const 1))) (i32.const 8)))))"#);
    let said = numbers(&outcome);
    assert_eq!(said.len(), 16);
    assert!(said.iter().all(|answer| *answer != 0), "{said:?}");
}

#[test]
fn a_program_that_wants_anything_else_is_not_loaded() {
    let bytes = wat::parse_str(r#"(module (import "env" "system" (func (param i32))))"#)
        .expect("the test program");
    assert!(Sandbox::new(&bytes, None).is_err());
}

#[test]
fn an_endless_loop_is_stopped() {
    let started = Instant::now();
    let outcome = run_briefly(r#"(func (export "_start") (loop $on (br $on)))"#);
    assert_eq!(outcome.ended, Ended::OutOfTime);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_long_sleep_is_stopped() {
    let started = Instant::now();
    // One clock to wait for, an hour away.
    let outcome = run_briefly(
        r#"(func (export "_start")
        (i32.store (i32.const 16) (i32.const 1))
        (i64.store (i32.const 24) (i64.const 3600000000000))
        (drop (call $poll_oneoff (i32.const 0) (i32.const 200) (i32.const 1) (i32.const 300))))"#,
    );
    assert_eq!(outcome.ended, Ended::OutOfTime);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn memory_stops_growing_at_its_limit() {
    let outcome = run(r#"(func (export "_start")
        (loop $more (br_if $more (i32.ne (memory.grow (i32.const 1)) (i32.const -1))))
        (call $say (memory.size)))"#);
    assert_eq!(numbers(&outcome), [256], "16 MiB in pages of 64 KiB");
}

#[test]
fn a_table_cannot_be_used_to_fill_memory() {
    let outcome = run(r#"(table $t 1 funcref) (func (export "_start")
        (call $say (table.grow $t (ref.null func) (i32.const 100000000))))"#);
    assert_eq!(numbers(&outcome), [-1]);
}

#[test]
fn throwing_without_end_does_not_fill_memory() {
    let outcome = run(
        r#"(tag $error (param i64 i64)) (func (export "_start") (local $n i32)
        (loop $on
          (block $caught (result i64 i64)
            (try_table (catch $error $caught) (throw $error (i64.const 1) (i64.const 2)))
            unreachable)
          drop drop
          (br_if $on (i32.lt_u (local.tee $n (i32.add (local.get $n) (i32.const 1))) (i32.const 200000))))
        (call $say (local.get $n)))"#,
    );
    assert_eq!(numbers(&outcome), [200_000]);
}

#[test]
fn errors_that_hold_each_other_stop_at_the_memory_limit() {
    // Each error carries the one before it, so none can be forgotten.
    let sandbox = sandbox(
        r#"(tag $error (param exnref i64)) (func (export "_start") (local $last exnref)
        (loop $on
          (block $caught (result exnref)
            (try_table (catch_all_ref $caught) (throw $error (local.get $last) (i64.const 1)))
            unreachable)
          (local.set $last)
          (br $on)))"#,
    );
    let outcome = sandbox.run(&[], b"", small());
    assert!(matches!(outcome.ended, Ended::Broke(_)), "{outcome:?}");
}

#[test]
fn too_much_output_is_stopped_and_kept_to_its_limit() {
    for stream in [1, 2] {
        let outcome = run(&format!(
            r#"(func (export "_start")
                 (i32.store (i32.const 4) (i32.const 60000))
                 (loop $on
                   (drop (call $fd_write (i32.const {stream}) (i32.const 0) (i32.const 1) (i32.const 8)))
                   (br $on)))"#
        ));
        assert_eq!(outcome.ended, Ended::TooMuchOutput);
        assert!(outcome.output.len() <= small().output_bytes);
        assert!(outcome.errors.len() <= small().output_bytes);
    }
}

#[test]
fn opening_files_without_end_is_refused() {
    let library = tempfile::tempdir().expect("a folder");
    std::fs::write(library.path().join("allowed"), "yes").expect("a file");
    let outcome = run_with(
        r#"(data (i32.const 0) "allowed")
           (func (export "_start") (local $n i32)
             (loop $on
               (if (i32.eqz (call $path_open (i32.const 3) (i32.const 1) (i32.const 0) (i32.const 7) (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 900)))
                 (then (local.set $n (i32.add (local.get $n) (i32.const 1)))
                   (br_if $on (i32.lt_u (local.get $n) (i32.const 5000))))))
             (call $say (local.get $n)))"#,
        library.path(),
    );
    let Ended::Broke(why) = &outcome.ended else {
        panic!("{outcome:?}");
    };
    assert!(why.contains("resource table"), "{why}");
}

#[test]
fn a_crash_ends_the_program_and_nothing_else() {
    let crashes = [
        r#"(func $deep (call $deep)) (func (export "_start") (call $deep))"#,
        r#"(func (export "_start") (drop (i32.load (i32.const -4))))"#,
        r#"(func (export "_start") (drop (i32.div_u (i32.const 1) (i32.const 0))))"#,
        r#"(func (export "_start") unreachable)"#,
        r#"(func (export "_start") (drop (call $random_get (i32.const 0) (i32.const -1))) unreachable)"#,
        r#"(func (export "_start") (drop (call $fd_write (i32.const 1) (i32.const -8) (i32.const -1) (i32.const 0))) unreachable)"#,
    ];
    for crash in crashes {
        let outcome = run(crash);
        assert!(
            matches!(outcome.ended, Ended::Broke(_)),
            "{crash}: {outcome:?}"
        );
    }
    assert_eq!(run(r#"(func (export "_start"))"#).ended, Ended::Finished(0));
}

#[test]
fn each_run_starts_afresh() {
    let program = r#"(global $n (mut i32) (i32.const 0)) (func (export "_start")
        (global.set $n (i32.add (global.get $n) (i32.const 1)))
        (i32.store (i32.const 2000) (i32.add (i32.load (i32.const 2000)) (i32.const 1)))
        (call $say (global.get $n)) (call $say (i32.load (i32.const 2000))))"#;
    let sandbox = sandbox(program);
    for _ in 0..3 {
        assert_eq!(numbers(&sandbox.run(&[], b"", small())), [1, 1]);
    }
}

/// Hands out the same place for every answer, and asks with the first
/// `length` bytes at `at`.
fn asking(at: i64, length: i64, place: i64) -> String {
    format!(
        r#"(data (i32.const 0) "what now?")
           (func (export "host_alloc") (param i32) (result i32) (i32.const {place}))
           (func (export "_start")
             (call $say (call $ask (i32.const {at}) (i32.const {length}) (i32.const 900) (i32.const 904)))
             (drop (call $fd_write (i32.const 1) (i32.const 900) (i32.const 1) (i32.const 1016))))"#
    )
}

#[test]
fn a_program_can_ask_and_hears_the_answer() {
    let mut heard = Vec::new();
    let outcome = sandbox(&asking(0, 9, 5000)).converse(&[], b"", small(), |question| {
        heard.push(question.to_vec());
        Some(b"wait".to_vec())
    });
    assert_eq!(outcome.ended, Ended::Finished(0));
    assert_eq!(heard, [b"what now?"]);
    assert_eq!(outcome.output, b"\0\0\0\0wait");
}

#[test]
fn nobody_answers_a_program_that_is_only_run() {
    assert_eq!(numbers(&run(&asking(0, 9, 5000))), [-1]);
}

#[test]
fn a_question_or_answer_outside_its_memory_goes_nowhere() {
    let end = 2 * 65536;
    for (at, length, place) in [
        (end - 1, 9, 5000),
        (-1, 9, 5000),
        (0, -1, 5000),
        (0, 9, end - 1),
        (0, 9, -1),
        (0, 9, 0),
    ] {
        let outcome = sandbox(&asking(at, length, place))
            .converse(&[], b"", small(), |_| Some(b"wait".to_vec()));
        assert_eq!(numbers(&outcome), [-2], "{at} {length} {place}");
    }
}

#[test]
fn a_refused_question_is_heard_as_one() {
    let outcome = sandbox(&asking(0, 9, 5000)).converse(&[], b"", small(), |_| None);
    assert_eq!(numbers(&outcome), [-2]);
}

#[test]
fn asking_does_not_wait_on_the_programs_time() {
    let limits = Limits {
        time: Duration::from_secs(1),
        ..small()
    };
    let slow = |_: &[u8]| {
        std::thread::sleep(Duration::from_millis(1500));
        Some(Vec::new())
    };
    let outcome = sandbox(&asking(0, 9, 5000)).converse(&[], b"", limits, slow);
    assert_eq!(numbers(&outcome), [0]);

    let then_never_ends = r#"
        (func (export "host_alloc") (param i32) (result i32) (i32.const 5000))
        (func (export "_start")
          (drop (call $ask (i32.const 0) (i32.const 9) (i32.const 900) (i32.const 904)))
          (loop $on (br $on)))"#;
    let outcome = sandbox(then_never_ends).converse(&[], b"", limits, slow);
    assert_eq!(outcome.ended, Ended::OutOfTime);
}

#[test]
fn a_program_cannot_ask_while_it_is_being_answered() {
    let program = r#"
        (func (export "host_alloc") (param i32) (result i32)
          (call $say (call $ask (i32.const 0) (i32.const 1) (i32.const 900) (i32.const 904)))
          (i32.const 5000))
        (func (export "_start")
          (call $say (call $ask (i32.const 0) (i32.const 1) (i32.const 900) (i32.const 904))))"#;
    let outcome = sandbox(program).converse(&[], b"", small(), |_| Some(Vec::new()));
    assert_eq!(numbers(&outcome), [-2, 0]);
}
