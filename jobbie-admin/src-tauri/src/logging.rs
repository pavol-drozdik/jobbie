//! Log to stderr and keep a tail in memory so the UI can show startup diagnostics
//! (replaces the Electron "API stderr excerpt").

use std::collections::VecDeque;
use std::io::Write;

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

const MAX_LINES: usize = 200;

static TAIL: Lazy<Mutex<VecDeque<String>>> = Lazy::new(|| Mutex::new(VecDeque::new()));

pub fn tail() -> String {
    TAIL.lock().iter().cloned().collect::<Vec<_>>().join("\n")
}

pub fn push_line(line: impl Into<String>) {
    let mut t = TAIL.lock();
    for l in line.into().lines() {
        if t.len() >= MAX_LINES {
            t.pop_front();
        }
        t.push_back(l.to_string());
    }
}

#[derive(Clone, Copy)]
struct TeeWriter;

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        push_line(String::from_utf8_lossy(buf).trim_end().to_string());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

impl<'a> MakeWriter<'a> for TeeWriter {
    type Writer = TeeWriter;
    fn make_writer(&'a self) -> Self::Writer {
        *self
    }
}

pub fn init() {
    let filter = EnvFilter::try_from_env("JOBBIE_ADMIN_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,hyper=warn,reqwest=warn,russh=warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_target(false)
        .with_writer(TeeWriter)
        .try_init();
}
