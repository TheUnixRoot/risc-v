//! Pruebas del ejecutable real: `run`, `examples` y arranque del servidor.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rv32-studio");

fn cli(args: &[&str]) -> Output {
    Command::new(BIN).args(args).output().unwrap()
}
fn json(args: &[&str]) -> Value {
    let out = cli(args);
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
}
fn example(id: &str) -> String {
    format!(
        "{}/../rv32-core/examples_asm/{id}.s",
        env!("CARGO_MANIFEST_DIR")
    )
}
fn temp(name: &str, content: &str) -> String {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path.to_str().unwrap().to_owned()
}

#[test]
fn run_reports_json_metrics() {
    let file = example("02_hazards_forwarding");
    let on = json(&[
        "run",
        &file,
        "--mode",
        "pipeline",
        "--forwarding",
        "on",
        "--json",
    ]);
    let off = json(&["run", &file, "--forwarding", "off", "--json"]);
    let single = json(&["run", &file, "--mode", "single", "--json"]);
    let cycles = |v: &Value| v["metrics"]["cycles"].as_u64().unwrap();
    assert!(cycles(&single) < cycles(&on) && cycles(&on) < cycles(&off));
    for v in [&on, &off] {
        assert_eq!(v["registers"], single["registers"]);
        assert_eq!(v["console"], single["console"]);
        assert_eq!(v["halt"]["reason"], "exit");
    }
}

#[test]
fn run_accepts_cache_specs_and_predictors() {
    let v = json(&[
        "run",
        "example:04_cache_row_vs_col",
        "--predictor",
        "2bit",
        "--cache-l1d",
        "sets=8,ways=4,line=32,repl=fifo,policy=wt,alloc=off,penalty=20",
        "--cache-l1i",
        "on",
        "--json",
    ]);
    assert_eq!(v["config"]["l1d"]["ways"], 4);
    assert_eq!(v["config"]["l1d"]["replacement"], "fifo");
    assert!(v["l1d"]["hit_rate"].as_f64().unwrap() > 0.4);
    assert!(v["l1i"]["hit_rate"].as_f64().unwrap() > 0.9);
}

#[test]
fn exit_codes() {
    let code = |args: &[&str]| cli(args).status.code().unwrap();
    let exit = temp("exit.s", "li a0, 42\nli a7, 93\necall");
    let trap = temp("trap.s", "lw a0, 0(zero)");
    let forever = temp("forever.s", "j .");
    let broken = temp("broken.s", "nop\nfoo");
    assert_eq!(code(&["run", &exit]), 42);
    assert_eq!(code(&["run", &trap]), 3);
    assert_eq!(code(&["run", &forever, "--max-cycles", "1000"]), 4);
    assert_eq!(code(&["run", "no-existe.s"]), 2);
    assert_eq!(code(&["run", &exit, "--cache-l1d", "sets=3"]), 2);
    let out = cli(&["run", &broken]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Error en línea 2, columna 1"));
}

#[test]
fn run_elf_and_human_output() {
    let elf = format!(
        "{}/../rv32-core/tests/fixtures/primes.elf",
        env!("CARGO_MANIFEST_DIR")
    );
    let out = cli(&["run", &elf]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(75));
    assert!(text.starts_with("primos: 2 3 5 7") && text.contains("CPI"));
}

#[test]
fn examples_can_be_listed_and_printed() {
    let list = cli(&["examples"]);
    assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 10);
    for id in ["01_fibonacci", "08_snake_64x64"] {
        let one = cli(&["examples", id]);
        assert_eq!(one.stdout, std::fs::read(example(id)).unwrap());
    }
}

#[test]
fn server_starts_and_answers_the_healthcheck() {
    let mut child = Command::new(BIN)
        .args(["serve", "--host", "127.0.0.1", "--port", "0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line
        .split("127.0.0.1:")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .unwrap()
        .to_owned();
    let healthy = cli(&["healthcheck", "--port", &port]);
    // Puerto ocupado: error claro en lugar de pánico.
    let busy = cli(&["serve", "--host", "127.0.0.1", "--port", &port]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(healthy.status.success(), "{healthy:?}");
    assert_eq!(busy.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&busy.stderr).contains("--port"));
    assert!(!cli(&["healthcheck", "--port", &port]).status.success());
}

/// `docker stop` y Ctrl+C funcionan aunque un cliente deje una petición a medias.
#[cfg(unix)]
#[test]
fn server_stops_with_a_stuck_client() {
    use std::io::Write;
    let mut server = Command::new(BIN)
        .args(["serve", "--host", "127.0.0.1", "--port", "0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr = line.split("http://").nth(1).unwrap();
    let addr = addr.split_whitespace().next().unwrap();
    let mut stuck = std::net::TcpStream::connect(addr).unwrap();
    stuck.write_all(b"GET /api/hea").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));

    let kill = Command::new("kill")
        .args(["-TERM", &server.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = server.try_wait().unwrap() {
            break s;
        }
        if start.elapsed().as_secs() > 8 {
            server.kill().unwrap();
            panic!("el servidor no se detuvo");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(0));
}

#[test]
fn uart_output_is_shown() {
    let src = "li t0, 0x40020000\nli t1, 72\nsw t1, 0(t0)\nli t1, 105\nsw t1, 0(t0)\n";
    let out = cli(&["run", &temp("uart.s", src)]);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("UART\nHi\n"), "{text}");
}
