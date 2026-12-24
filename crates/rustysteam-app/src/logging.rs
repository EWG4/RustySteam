//! Structured logs, to stderr and to the in-app log view, without credentials.

use rustysteam_proto::redact::scrub;
use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

const DEFAULT_FILTER: &str = "info,steam_vent=warn";
const CAPACITY: usize = 500;

#[derive(Debug, Clone)]
pub struct LogLine {
    /// Seconds since the program started.
    pub time: f32,
    pub level: Level,
    pub target: &'static str,
    pub text: String,
}

/// The most recent log lines.
#[derive(Clone, Default)]
pub struct LogBuffer(Arc<Mutex<VecDeque<LogLine>>>);

impl LogBuffer {
    fn push(&self, line: LogLine) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == CAPACITY {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    pub fn snapshot(&self) -> Vec<LogLine> {
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().cloned().collect()
    }
}

struct BufferLayer {
    buffer: LogBuffer,
    started: Instant,
}

impl<S: Subscriber> Layer<S> for BufferLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let mut text = Text::default();
        event.record(&mut text);
        self.buffer.push(LogLine {
            time: self.started.elapsed().as_secs_f32(),
            level: *event.metadata().level(),
            target: event.metadata().target(),
            text: scrub(&format!("{}{}", text.message, text.fields)).into_owned(),
        });
    }
}

#[derive(Default)]
struct Text {
    message: String,
    fields: String,
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        // Writing to a string cannot fail.
        let _ = match field.name() {
            "message" => write!(self.message, "{value:?}"),
            name => write!(self.fields, " {name}={value:?}"),
        };
    }
}

/// Scrubs whole lines on their way to stderr. The `fmt` layer writes one line per call.
struct ScrubbedStderr;

impl io::Write for ScrubbedStderr {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let line = String::from_utf8_lossy(bytes);
        io::stderr().write_all(scrub(&line).as_bytes())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

pub fn init(json: bool) -> LogBuffer {
    let buffer = LogBuffer::default();
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| DEFAULT_FILTER.into());
    let format = tracing_subscriber::fmt::layer().with_writer(|| ScrubbedStderr);
    let format = if json {
        format.json().boxed()
    } else {
        format.with_ansi(false).boxed()
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(BufferLayer {
            buffer: buffer.clone(),
            started: Instant::now(),
        })
        .with(format)
        .init();
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffered_lines_are_scrubbed_and_bounded() {
        let buffer = LogBuffer::default();
        let subscriber = tracing_subscriber::registry().with(BufferLayer {
            buffer: buffer.clone(),
            started: Instant::now(),
        });
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(password = "hunter2", count = 3, "logging on");
            assert_eq!(
                buffer.snapshot()[0].text,
                "logging on password=\"[REDACTED]\" count=3"
            );
            for _ in 0..CAPACITY + 5 {
                tracing::info!("x");
            }
        });
        assert_eq!(buffer.snapshot().len(), CAPACITY);
    }
}
