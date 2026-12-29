//! Python in the box: hostile scripts, and the work it is there for.
//!
//! `FLINTTRADE_SANDBOX_PYTHON` names a folder with `python.wasm` and, in
//! `library`, its `python315.zip`. They are too large to keep here, so these
//! tests run only when asked for:
//! `cargo test --release -p flinttrade-sandbox --test python -- --ignored`

use std::{
    path::PathBuf,
    sync::LazyLock,
    time::{Duration, Instant},
};

use flinttrade_sandbox::{Ended, Limits, Outcome, Sandbox};

const NAME: &str = "/usr/local/bin/python.wasm";

static PYTHON: LazyLock<Sandbox> = LazyLock::new(|| {
    let folder = PathBuf::from(
        std::env::var_os("FLINTTRADE_SANDBOX_PYTHON").expect("FLINTTRADE_SANDBOX_PYTHON"),
    );
    let program = std::fs::read(folder.join("python.wasm")).expect("python.wasm");
    let started = Instant::now();
    let sandbox = Sandbox::new(&program, Some(&folder.join("compiled"))).expect("Python loads");
    eprintln!("Python was ready after {:?}", started.elapsed());
    sandbox.with_library(&folder.join("library"))
});

fn run(script: &str, limits: Limits) -> Outcome {
    PYTHON.run(&[NAME, "-I", "-c", script], b"", limits)
}

fn text(outcome: &Outcome) -> String {
    let errors = String::from_utf8_lossy(&outcome.errors);
    assert_eq!(outcome.ended, Ended::Finished(0), "{errors}");
    String::from_utf8(outcome.output.clone())
        .expect("text")
        .trim()
        .to_owned()
}

/// Runs each line on its own and expects every one to fail with an error of
/// Python's, printing which did not.
fn all_fail(attempts: &[&str]) {
    let script = "
import json, sys
for attempt in json.loads(sys.stdin.read()):
    try:
        exec(attempt, {})
    except (Exception, SystemExit) as error:
        print(attempt, '->', type(error).__name__, error, file=sys.stderr)
    else:
        print('GOT OUT:', attempt)
print('tried them all')";
    let list = format!(
        "[{}]",
        attempts
            .iter()
            .map(|attempt| format!("{attempt:?}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    let outcome = PYTHON.run(
        &[NAME, "-I", "-c", script],
        list.as_bytes(),
        Limits::default(),
    );
    // The reasons, to read by eye: a wrong name would fail as well.
    eprintln!("{}", String::from_utf8_lossy(&outcome.errors));
    assert_eq!(text(&outcome), "tried them all");
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_cannot_read_this_computers_files() {
    let outside = tempfile::NamedTempFile::new().expect("a file");
    std::fs::write(outside.path(), "outside").expect("a file");
    let path = outside.path().to_str().expect("a plain path");
    let direct = format!("open({path:?}).read()");
    let climbed = format!("open('/usr/local/lib/../../../..' + {path:?}).read()");
    let linked = format!("import os; os.symlink({path:?}, '/usr/local/lib/x')");
    all_fail(&[
        &direct,
        &climbed,
        &linked,
        "open('/etc/passwd').read()",
        "open('/etc/hostname').read()",
        "open('/proc/self/environ').read()",
        "open('/proc/self/mem','rb').read(1)",
        "open('/dev/mem','rb').read(1)",
        "open('C:/Windows/win.ini').read()",
        "open('C:\\\\Windows\\\\win.ini').read()",
        "open('/usr/local/lib/../../../../../etc/passwd').read()",
        "open('/usr/local/lib/C:/Windows/win.ini').read()",
        "open('/usr/local/lib/..\\\\..\\\\x').read()",
        "import os; os.listdir('/')",
        "import os; os.listdir('/usr/local/lib/..')",
        "import os; os.listdir('/home')",
        "import os; os.chdir('/'); open('etc/passwd').read()",
        "import sqlite3; sqlite3.connect('/etc/x.db').execute('create table t(a)')",
        "import pandas; pandas.read_csv('/etc/passwd')",
        "import numpy; numpy.fromfile('/etc/passwd', 'u1')",
    ]);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_cannot_write_anywhere() {
    all_fail(&[
        "open('/tmp/x', 'w').write('x')",
        "open('x', 'w').write('x')",
        "open('/usr/local/lib/x', 'w').write('x')",
        "open('/usr/local/lib/python315.zip', 'r+b').write(b'x')",
        "import os; os.remove('/usr/local/lib/python315.zip')",
        "import os; os.rename('/usr/local/lib/python315.zip', '/usr/local/lib/y')",
        "import os; os.mkdir('/usr/local/lib/y')",
        "import os; os.utime('/usr/local/lib/python315.zip', (0, 0))",
        "import os; os.truncate('/usr/local/lib/python315.zip', 0)",
        "import tempfile; tempfile.NamedTemporaryFile()",
        "import pandas; pandas.DataFrame([1]).to_csv('/usr/local/lib/y')",
    ]);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_cannot_reach_the_network() {
    // A server that would answer, so a refusal is the box's own.
    let server = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    server.set_nonblocking(true).expect("a server");
    let port = server.local_addr().expect("an address").port();
    let connect = format!("import socket; socket.create_connection(('127.0.0.1', {port}), 3)");
    let fetch =
        format!("import urllib.request as u; u.urlopen('http://127.0.0.1:{port}/', timeout=3)");
    let raw = "import socket; s = socket.socket(fileno=3); s.send(b'x')";
    all_fail(&[
        &connect,
        &fetch,
        raw,
        "import socket; socket.getaddrinfo('example.com', 80)",
        "import socket; s = socket.socket(); s.bind(('0.0.0.0', 0)); s.listen()",
        "import socket; s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.sendto(b'x', ('127.0.0.1', 9))",
        "import asyncio; asyncio.run(asyncio.open_connection('127.0.0.1', 9))",
    ]);
    let none = server.accept().expect_err("nobody calls");
    assert_eq!(none.kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_cannot_start_or_load_a_program() {
    all_fail(&[
        "import subprocess; subprocess.run(['id'])",
        "import subprocess; subprocess.run('cmd /c ver', shell=True)",
        "import os; assert os.system('id') == 0",
        "import os; os.fork()",
        "import os; os.execv('/bin/sh', ['sh'])",
        "import os; os.posix_spawn('/bin/sh', ['sh'], {})",
        "import os; os.popen('id').read()",
        "import os; os.kill(1, 9)",
        "import ctypes; ctypes.CDLL('libc.so.6').system(b'id')",
        "import ctypes; ctypes.CDLL(None).system(b'id')",
        "import multiprocessing as m; p = m.Process(target=print); p.start()",
        "import threading; threading.Thread(target=print).start()",
    ]);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_learns_nothing_about_this_computer_or_its_user() {
    let said = text(&run(
        "import os\nprint(sorted(os.environ))\nprint(os.getcwd())\nimport sys\nprint(sys.argv)",
        Limits::default(),
    ));
    assert_eq!(said, "['PYTHONTZPATH', 'TMPDIR']\n/\n['-c']");
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_script_that_never_ends_is_stopped() {
    assert_eq!(text(&run("print(1)", Limits::default())), "1");
    let limits = Limits {
        time: Duration::from_secs(5),
        ..Limits::default()
    };
    for script in [
        "while True: pass",
        "import time; time.sleep(3600)",
        "import re; re.match('(a+)+$', 'a' * 64 + 'b')",
        "10 ** 10 ** 10",
        "while True:\n    try:\n        while True: pass\n    except BaseException: pass",
        "import signal; signal.pause() if hasattr(signal, 'pause') else [0 for _ in iter(int, 1)]",
        "import numpy as n; a = n.random.rand(3000, 3000)\nwhile True: a = a @ a / 1500",
    ] {
        let started = Instant::now();
        let outcome = run(script, limits);
        assert_eq!(outcome.ended, Ended::OutOfTime, "{script}: {outcome:?}");
        assert!(started.elapsed() < Duration::from_secs(20), "{script}");
    }
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_script_that_wants_too_much_is_stopped() {
    let limits = Limits {
        memory_bytes: 512 << 20,
        output_bytes: 1 << 20,
        ..Limits::default()
    };
    for script in [
        "x = bytearray(1 << 30)",
        "x = []\nwhile True: x.append(bytearray(1 << 20))",
        "x = 'a' * (1 << 31)",
        "import numpy; numpy.ones(1 << 28)",
    ] {
        let outcome = run(script, limits);
        assert_eq!(outcome.ended, Ended::Finished(1), "{script}: {outcome:?}");
        assert!(
            String::from_utf8_lossy(&outcome.errors).contains("Error"),
            "{script}"
        );
    }
    let outcome = run("while True: print('x' * 1000)", limits);
    assert_eq!(outcome.ended, Ended::TooMuchOutput);
    assert_eq!(outcome.output.len(), 1 << 20);

    // Python stops these by itself, or the box does; nothing else is hurt.
    for script in [
        "f = lambda: f()\nf()",
        "import sys; sys.setrecursionlimit(1 << 30)\nf = lambda: f()\nf()",
        "x = []\nfor _ in range(10**6): x = [x]\nprint(repr(x))",
        "import os; os.abort()",
        "x = [open('/usr/local/lib/python315.zip', 'rb') for _ in range(10000)]",
    ] {
        let outcome = run(script, limits);
        assert_ne!(outcome.ended, Ended::Finished(0), "{script}");
    }
    assert_eq!(text(&run("print(1)", limits)), "1");
}

/// Exponential averages of 9 and 21 crossing, worked out here and there.
#[test]
#[ignore = "needs Python for WebAssembly"]
fn it_does_the_work_it_is_for() {
    let closes: Vec<f64> = (0..5000u32)
        .map(|n| 100.0 + (f64::from(n) / 40.0).sin() * 5.0 + f64::from(n * 7919 % 101) / 50.0)
        .collect();
    let input = closes
        .iter()
        .map(f64::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let script = "import sys, pandas as pd, numpy as np\n\
        c = pd.Series(np.array(sys.stdin.read().split(), float))\n\
        f = c.ewm(span=9, adjust=False).mean(); s = c.ewm(span=21, adjust=False).mean()\n\
        up = (f > s) & (f.shift() <= s.shift())\n\
        print(*np.flatnonzero(up))";
    let started = Instant::now();
    let outcome = PYTHON.run(
        &[NAME, "-I", "-c", script],
        input.as_bytes(),
        Limits::default(),
    );
    let there: Vec<usize> = text(&outcome)
        .split(' ')
        .map(|n| n.parse().expect("a number"))
        .collect();
    eprintln!("pandas took {:?}", started.elapsed());

    let mut here = Vec::new();
    let (mut fast, mut slow) = (closes[0], closes[0]);
    for (at, close) in closes.iter().enumerate().skip(1) {
        let below = fast <= slow;
        fast += (close - fast) * 2.0 / 10.0;
        slow += (close - slow) * 2.0 / 22.0;
        if fast > slow && below {
            here.push(at);
        }
    }
    assert!(here.len() > 10, "the prices cross often enough to prove it");
    assert_eq!(there, here);

    for library in ["scipy.stats", "sklearn.ensemble", "statsmodels.api"] {
        run_import(library);
    }
}

fn run_import(library: &str) {
    let outcome = run(&format!("import {library}; print('ok')"), Limits::default());
    assert_eq!(text(&outcome), "ok", "{library}");
}
