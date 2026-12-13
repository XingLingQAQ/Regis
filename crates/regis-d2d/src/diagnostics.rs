//! Opt-in, in-memory timings; REGIS_TRACE is written only when the window exits.

use std::{
    cell::RefCell,
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Trace {
    path: PathBuf,
    origin: Instant,
    entries: Vec<(&'static str, Duration, Duration)>,
    layout_hits: u64,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = RefCell::new(std::env::var_os("REGIS_TRACE").map(|path| Trace {
        path: path.into(),
        origin: Instant::now(),
        entries: Vec::new(),
        layout_hits: 0,
    }));
}

pub struct Span {
    name: &'static str,
    start: Option<Instant>,
}

pub fn span(name: &'static str) -> Span {
    Span {
        name,
        start: TRACE.with(|trace| trace.borrow().as_ref().map(|_| Instant::now())),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            TRACE.with(|trace| {
                let mut trace = trace.borrow_mut();
                let trace = trace.as_mut().expect("enabled trace");
                trace
                    .entries
                    .push((self.name, start - trace.origin, start.elapsed()));
            });
        }
    }
}

pub(crate) fn layout_hit() {
    TRACE.with(|trace| {
        if let Some(trace) = trace.borrow_mut().as_mut() {
            trace.layout_hits += 1;
        }
    });
}

pub fn flush() -> std::io::Result<()> {
    TRACE.with(|trace| {
        if let Some(trace) = trace.borrow_mut().take() {
            let counters = trace.path.with_extension("counters.csv");
            std::fs::write(
                counters,
                format!("counter,count\nlayout.hit,{}\n", trace.layout_hits),
            )?;
            let mut file = std::io::BufWriter::new(std::fs::File::create(trace.path)?);
            writeln!(file, "stage,start_us,duration_us")?;
            for (name, start, elapsed) in trace.entries {
                writeln!(file, "{name},{},{}", start.as_micros(), elapsed.as_micros())?;
            }
            file.flush()?;
        }
        Ok(())
    })
}
