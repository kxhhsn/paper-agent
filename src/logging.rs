//! Log lines go to stderr and into a short history the control page can show.

use std::collections::VecDeque;
use std::io::Write;

use log::{Level, LevelFilter, Log, Metadata, Record};
use parking_lot::Mutex;

const KEEP: usize = 300;

struct Logger {
    lines: Mutex<VecDeque<String>>,
    libraries: LevelFilter,
}

static LOGGER: Logger = Logger { lines: Mutex::new(VecDeque::new()), libraries: LevelFilter::Error };

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let own = metadata.target().starts_with("paper_agent");
        metadata.level() <= if own { log::max_level() } else { self.libraries }
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let mark = match record.level() {
            Level::Error => "错误",
            Level::Warn => "警告",
            Level::Info => "信息",
            Level::Debug | Level::Trace => "调试",
        };
        let line = format!("{} [{mark}] {}", jiff::ZonedDateTime::now().strftime("%m-%d %H:%M:%S"), record.args());
        let _ = writeln!(std::io::stderr(), "{line}");
        if record.level() <= Level::Info {
            let mut lines = self.lines.lock();
            if lines.len() >= KEEP {
                lines.pop_front();
            }
            lines.push_back(line);
        }
    }

    fn flush(&self) {}
}

pub fn init(verbose: bool) {
    log::set_max_level(if verbose { LevelFilter::Debug } else { LevelFilter::Info });
    let _ = log::set_logger(&LOGGER);
}

/// The most recent messages, oldest first.
pub fn recent() -> Vec<String> {
    LOGGER.lines.lock().iter().cloned().collect()
}
