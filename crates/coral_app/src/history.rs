//! Writes finished commands to the history database on a background thread,
//! so the UI never waits on the disk.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};

use coral_history::{Entry, History};

static WRITER: OnceLock<Option<Sender<Entry>>> = OnceLock::new();

fn writer() -> Option<&'static Sender<Entry>> {
    WRITER
        .get_or_init(|| {
            let (tx, rx) = channel::<Entry>();
            std::thread::Builder::new()
                .name("history".into())
                .spawn(move || {
                    let db = match History::open(&coral_history::default_path()) {
                        Ok(db) => db,
                        Err(e) => {
                            eprintln!("coral: historial no disponible: {e}");
                            return;
                        }
                    };
                    for e in rx {
                        if let Err(err) = db.add(&e) {
                            eprintln!("coral: no pude guardar en el historial: {err}");
                        }
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

pub fn record(e: Entry) {
    if let Some(tx) = writer() {
        let _ = tx.send(e);
    }
}
