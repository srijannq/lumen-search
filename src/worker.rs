use crate::{
    catalog::{self, Index},
    platform,
    search::{Engine, Hit},
};
use std::{
    collections::HashSet,
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::*},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
pub const UPDATE: u32 = WM_APP + 1;
pub enum Reply {
    Hits(usize, Vec<Hit>),
    Status(String),
}
enum Job {
    Query(usize, String, usize),
    Refresh,
    Built(std::io::Result<Arc<Index>>),
    Change(Option<String>),
    Used(Hit),
}
pub struct Worker {
    tx: Sender<Job>,
    pub rx: Receiver<Reply>,
    pub id: Arc<AtomicUsize>,
}
impl Worker {
    #[cfg(test)]
    pub fn detached() -> Self {
        Self {
            tx: mpsc::channel().0,
            rx: mpsc::channel().1,
            id: Arc::new(AtomicUsize::new(0)),
        }
    }
    pub fn query(&self, s: &str, scope: usize) {
        let id = self.id.fetch_add(1, Relaxed) + 1;
        let _ = self.tx.send(Job::Query(id, s.to_owned(), scope));
    }
    pub fn refresh(&self) {
        let _ = self.tx.send(Job::Refresh);
    }
    pub fn used(&self, h: Hit) {
        let _ = self.tx.send(Job::Used(h));
    }
    pub fn start(hwnd: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let (out, replies) = mpsc::channel();
        let id = Arc::new(AtomicUsize::new(0));
        let w = Self {
            tx: tx.clone(),
            rx: replies,
            id: id.clone(),
        };
        thread::spawn(move || {
            let send = move |reply| {
                if out.send(reply).is_ok() {
                    unsafe {
                        PostMessageW(hwnd as _, UPDATE, 0, 0);
                    }
                }
            };
            let store = platform::store();
            let _ = fs::create_dir_all(&store);
            let path = store.join("catalog.bin");
            let mut e = Engine {
                index: Index::open(&path).ok(),
                apps: platform::applications(),
                ..Default::default()
            };
            for root in catalog::roots() {
                let events = tx.clone();
                platform::watch(root, move |name| {
                    let _ = events.send(Job::Change(name));
                });
            }
            let mut building = false;
            let mut requested = false;
            let mut damaged = false;
            let mut during = HashSet::new();
            let mut current = (0, String::new(), 0);
            let mut last_query = Instant::now();
            let mut last_build = Instant::now();
            let mut pending = false;
            let mut apps_dirty = false;
            if let Some(idx) = &e.index {
                send(Reply::Status(format!(
                    "{} apps   ·   {} items   ·   {} skipped",
                    e.apps.len(),
                    idx.count,
                    idx.denied
                )));
            }
            if e.index.is_none()
                || path
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_none_or(|age| age > Duration::from_secs(600))
            {
                let _ = tx.send(Job::Refresh);
            } else {
                requested = true;
            }
            loop {
                let job = rx.recv_timeout(if pending {
                    Duration::from_millis(180)
                } else {
                    Duration::from_secs(15)
                });
                let mut search = false;
                match job {
                    Ok(Job::Query(seq, s, scope)) => {
                        if id.load(Relaxed) != seq {
                            continue;
                        }
                        current = (seq, s, scope);
                        search = true;
                    }
                    Ok(Job::Used(h)) => {
                        e.recent.retain(|r| r.path != h.path);
                        e.recent.insert(0, h);
                        e.recent.truncate(20);
                    }
                    Ok(Job::Refresh) if !building => {
                        building = true;
                        last_build = Instant::now();
                        requested = false;
                        during.clear();
                        let publish = send.clone();
                        let end = tx.clone();
                        let dest = path.clone();
                        let count = e.apps.len();
                        let cached = e.index.is_some();
                        let status = move |n| {
                            publish(Reply::Status(if cached {
                                format!("{count} apps   ·   Refreshing files…")
                            } else {
                                format!("{count} apps   ·   Indexing {n} items…")
                            }))
                        };
                        status(0);
                        thread::spawn(move || {
                            use windows_sys::Win32::System::Threading::*;
                            unsafe {
                                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                            }
                            let _ = end.send(Job::Built(catalog::build(
                                &catalog::roots(),
                                &dest,
                                status,
                            )));
                        });
                    }
                    Ok(Job::Refresh) => {}
                    Ok(Job::Built(result)) => {
                        building = false;
                        match result {
                            Ok(idx) => {
                                e.changed.retain(|name, _| during.contains(name));
                                during.clear();
                                e.apps = platform::applications();
                                let suffix = if damaged {
                                    "   ·   Limited monitoring"
                                } else {
                                    ""
                                };
                                send(Reply::Status(format!(
                                    "{} apps   ·   {} items   ·   {} skipped{suffix}",
                                    e.apps.len(),
                                    idx.count,
                                    idx.denied
                                )));
                                e.index = Some(idx);
                                search = true;
                            }
                            Err(err) => send(Reply::Status(format!("Index error: {err}"))),
                        }
                    }
                    Ok(Job::Change(None)) => {
                        damaged = true;
                        requested = true
                    }
                    Ok(Job::Change(Some(name))) => {
                        if building {
                            during.insert(name.clone());
                        }
                        let hit = Hit::from_path(name.clone());
                        if name.ends_with(".lnk") {
                            apps_dirty = true
                        }
                        if hit.as_ref().is_some_and(|h| h.kind == catalog::DIR) {
                            requested = true
                        }
                        e.changed.insert(name, hit);
                        if e.changed.len() > 8000 {
                            requested = true
                        }
                        pending = true;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(_) => {}
                }
                if pending && last_query.elapsed() > Duration::from_millis(500) {
                    if apps_dirty {
                        e.apps = platform::applications();
                        apps_dirty = false
                    }
                    search = true;
                    pending = false;
                }
                if requested && !building && last_build.elapsed() > Duration::from_secs(3600) {
                    let _ = tx.send(Job::Refresh);
                }
                if search && !current.1.trim().is_empty() {
                    last_query = Instant::now();
                    let cancel = || current.0 != id.load(Relaxed);
                    let hits = e.run(&current.1, current.2, cancel);
                    if !cancel() {
                        send(Reply::Hits(current.0, hits))
                    }
                }
            }
        });
        w
    }
}
