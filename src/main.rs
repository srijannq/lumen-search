#![cfg_attr(not(test), windows_subsystem = "windows")]
mod calculator;
mod catalog;
mod platform;
mod search;
use std::{fs, time::Instant};
fn diagnostic() -> std::io::Result<()> {
    let dir = platform::store();
    fs::create_dir_all(&dir)?;
    let apps = platform::applications();
    let mut stats = format!(
        "apps {} fixed drives {}\n",
        apps.len(),
        catalog::roots().len()
    );
    let now = Instant::now();
    let file = dir.join("catalog.bin");
    let idx = if let Ok(i) = catalog::Index::open(&file) {
        i
    } else {
        catalog::build(&catalog::roots(), &file, |_| {})?
    };
    stats += &format!(
        "{} entries, {} skipped in {:?}\n",
        idx.count,
        idx.denied,
        now.elapsed()
    );
    let e = search::Engine {
        apps,
        index: Some(idx),
        ..Default::default()
    };
    for q in [
        "c",
        "ch",
        "chr",
        "chrome",
        "notepad",
        "doc",
        "budget",
        "invoice",
        "résumé",
        "pdf",
        "screenshot",
        "e",
        "sp",
        "spot",
        "spotlight",
        "excel",
        "music",
        "code",
        "report",
        "notes",
    ] {
        let t = Instant::now();
        let hits = e.run(q, 0, || false);
        stats += &format!("{q}: {} results in {:?}\n", hits.len(), t.elapsed());
    }
    platform::save_text("benchmark.txt", stats)
}
fn main() {
    if std::env::args().any(|x| x == "--benchmark") {
        if let Err(err) = diagnostic() {
            let _ = platform::save_text("benchmark.txt", err.to_string());
        }
    } else {
        window::run()
    }
}
mod paint;
mod worker;

mod view;
mod window;
