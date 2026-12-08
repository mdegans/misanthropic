//! A small stderr logger, so the backend needs no logging crate.
//!
//! By default nothing logged holds conversation content: this crate logs
//! counts, sizes, models and stop reasons, and every other crate is held to
//! warnings (misanthropic logs whole request bodies at debug). `--log-content`
//! lifts both: this crate's debug lines then quote each message, and
//! misanthropic's quote each request.

use log::{Level, LevelFilter, Log, Metadata, Record};

struct Stderr {
    /// This crate's level.
    own: LevelFilter,
    /// Every other crate's.
    others: LevelFilter,
}

impl Log for Stderr {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let limit =
            match metadata.target().starts_with(env!("CARGO_CRATE_NAME")) {
                true => self.own,
                false => self.others,
            };
        metadata.level() <= limit
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let level = match record.level() {
                Level::Error => "ERROR",
                Level::Warn => "WARN ",
                Level::Info => "INFO ",
                Level::Debug => "DEBUG",
                Level::Trace => "TRACE",
            };
            eprintln!("{level} {}: {}", record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

/// Install the logger: this crate at `level`, others at warnings, and both
/// at debug (or `level`, if finer) with `content`.
pub fn init(level: LevelFilter, content: bool) {
    let own = match content {
        true => level.max(LevelFilter::Debug),
        false => level,
    };
    let others = match content {
        true => own,
        false => LevelFilter::Warn.min(level),
    };
    let logger = Stderr { own, others };
    // Only fails if a logger is already set, which `main` never does twice.
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(own.max(others));
    }
}
