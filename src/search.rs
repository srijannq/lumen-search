use crate::catalog::*;
use memchr::memmem;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
    path::Path,
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub path: String,
    pub kind: u8,
}
impl Hit {
    pub fn from_path(path: String) -> Option<Self> {
        let p = Path::new(&path);
        let title = p.file_name()?.to_str()?.to_owned();
        let kind = kind(&title.to_lowercase(), p.metadata().ok()?.is_dir());
        Some(Self { title, path, kind })
    }
    pub fn label(&self) -> &'static str {
        match self.kind {
            APP | EXE => "Application",
            DIR => "Folder",
            DOC => "Document",
            _ => "File",
        }
    }
    pub fn parent(&self) -> &str {
        if self.kind == APP {
            return "Windows application";
        }
        Path::new(&self.path)
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or("")
    }
}
pub const FILTERS: [&str; 4] = ["All", "Apps", "Files", "Folders"];
fn is_app(kind: u8) -> bool {
    matches!(kind, APP | EXE)
}
fn allows(scope: usize, k: u8) -> bool {
    match scope {
        1 => is_app(k),
        2 => matches!(k, FILE | DOC),
        3 => k == DIR,
        _ => true,
    }
}
fn score(s: &[u8], pos: usize, len: usize, k: u8, weight: i8) -> i32 {
    let quality = if s.len() == len {
        210
    } else if pos == 0 && s.get(len) == Some(&b'.') {
        180
    } else if pos == 0 {
        136
    } else if !s[pos - 1].is_ascii_alphanumeric() {
        91
    } else {
        56
    };
    quality
        + match k {
            APP => 118,
            EXE => 20,
            DIR => 10,
            DOC => 29,
            _ => 0,
        }
        + weight as i32
        - (s.len().min(80) / 3) as i32
        - pos.min(32) as i32
}
fn fuzzy(name: &[u8], q: &[u8]) -> Option<i32> {
    let (mut j, mut cost) = (0, 0);
    for (i, &c) in name.iter().enumerate() {
        if c == q[j] {
            if i > 0 && name[i - 1].is_ascii_alphanumeric() {
                cost += 3
            }
            j += 1;
            if j == q.len() {
                return Some(74 - cost - i.min(60) as i32);
            }
        }
    }
    None
}

#[derive(Default)]
pub struct Engine {
    pub apps: Vec<Hit>,
    pub index: Option<Arc<Index>>,
    pub changed: HashMap<String, Option<Hit>>,
    pub recent: Vec<Hit>,
}
impl Engine {
    pub fn run(&self, query: &str, scope: usize, cancel: impl Fn() -> bool) -> Vec<Hit> {
        let query = query.trim().to_lowercase().replace('/', "\\");
        if query.is_empty() {
            return vec![];
        }
        let (dir, term) = query.rsplit_once('\\').unwrap_or(("", &query));
        let q = term.as_bytes();
        let finder = memmem::Finder::new(q);
        let mut result = Vec::new();
        let mut add = |h: &Hit, bonus: i32| {
            if !allows(scope, h.kind)
                || (!dir.is_empty() && !h.parent().to_lowercase().contains(dir))
            {
                return;
            }
            let lower = h.title.to_lowercase();
            let s = lower.as_bytes();
            let w = if h.kind == APP { 0 } else { weight(h.parent()) };
            let val = if let Some(pos) = finder.find(s) {
                score(s, pos, q.len(), h.kind, w)
            } else if h.kind == APP
                && q.len() > 1
                && let Some(v) = fuzzy(s, q)
            {
                v
            } else {
                return;
            };
            result.push(((is_app(h.kind), val + bonus), h.clone()))
        };
        for h in &self.apps {
            add(h, 0)
        }
        for h in self.changed.values().flatten() {
            add(h, 0)
        }
        for (n, h) in self.recent.iter().enumerate() {
            if h.kind == APP && !self.apps.contains(h) {
                continue;
            }
            if h.kind != APP && !Path::new(&h.path).exists() {
                continue;
            }
            add(h, 45 - n as i32)
        }
        if let Some(index) = &self.index {
            let mut top = BinaryHeap::with_capacity(161);
            let chunks: Vec<_> = index.chunks().collect();
            for (b, chunk) in chunks.iter().enumerate() {
                if cancel() {
                    return vec![];
                }
                let mut consider = |i: usize, r: &Row, pos: usize| {
                    if !allows(scope, r.kind) {
                        return;
                    }
                    let val = score(chunk.name(r), pos, q.len(), r.kind, r.weight);
                    // Apply the same priority before truncating the index candidates
                    // so a large number of exact file matches cannot displace an app.
                    let candidate = ((is_app(r.kind), val), Reverse(b), Reverse(i));
                    if top.len() >= 160 && top.peek().is_some_and(|&Reverse(w)| w >= candidate) {
                        return;
                    }
                    if !dir.is_empty() && !chunk.parent(r).to_lowercase().contains(dir) {
                        return;
                    }
                    if top.len() >= 160 {
                        top.pop();
                    }
                    top.push(Reverse(candidate));
                };
                if q.len() >= 3 {
                    // Skip nonmatching names in bulk using the vectorized substring finder.
                    let mut last = None;
                    for offset in finder.find_iter(chunk.keys) {
                        let Some(i) = chunk
                            .rows
                            .partition_point(|r| r.key as usize <= offset)
                            .checked_sub(1)
                        else {
                            continue;
                        };
                        if last == Some(i) {
                            continue;
                        }
                        last = Some(i);
                        let row = &chunk.rows[i];
                        let pos = offset - row.key as usize;
                        if pos + q.len() <= row.len as usize {
                            consider(i, row, pos)
                        }
                    }
                } else {
                    for (i, row) in chunk.rows.iter().enumerate() {
                        if let Some(pos) = finder.find(chunk.name(row)) {
                            consider(i, row, pos)
                        }
                    }
                }
            }
            for Reverse((rank, Reverse(b), Reverse(i))) in top {
                let c = &chunks[b];
                let r = &c.rows[i];
                let title = c.display(r).to_owned();
                let parent = c.parent(r);
                if !crate::platform::local_path(parent)
                    || title.is_empty()
                    || title.contains(['\\', '/', ':', '"'])
                    || title.ends_with([' ', '.'])
                    || title.to_lowercase().as_bytes() != c.name(r)
                    || kind(&title.to_lowercase(), r.kind == DIR) != r.kind
                {
                    continue;
                }
                let path = Path::new(parent)
                    .join(&title)
                    .to_string_lossy()
                    .into_owned();
                if self.changed.contains_key(&path) {
                    continue;
                }
                result.push((
                    rank,
                    Hit {
                        title,
                        path,
                        kind: r.kind,
                    },
                ));
            }
        }
        result.sort_unstable_by(|(a, x), (b, y)| {
            b.cmp(a)
                .then_with(|| x.title.cmp(&y.title))
                .then_with(|| x.path.cmp(&y.path))
        });
        let mut seen = HashSet::new();
        result
            .into_iter()
            .filter_map(|(_, h)| {
                let key = if h.kind == APP || h.path.to_ascii_lowercase().ends_with(".lnk") {
                    h.title.to_lowercase().trim_end_matches(".lnk").to_owned()
                } else {
                    h.path.to_lowercase()
                };
                seen.insert(key).then_some(h)
            })
            .take(100)
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking_and_scopes() {
        let mut e = Engine::default();
        for (s, k) in [
            ("Visual Studio Code", APP),
            ("Code", APP),
            ("code.pdf", DOC),
            ("Codex", DIR),
        ] {
            e.apps.push(Hit {
                title: s.into(),
                path: s.into(),
                kind: k,
            });
        }
        assert_eq!(e.run("CODE", 0, || false)[0].title, "Code");
        assert_eq!(e.run("vsc", 1, || false)[0].title, "Visual Studio Code");
        assert_eq!(e.run("code", 2, || false)[0].title, "code.pdf");
        assert_eq!(e.run("cod", 3, || false)[0].title, "Codex");
    }
    #[test]
    fn apps_beat_exact_files_and_folders_even_for_fuzzy_searches() {
        let mut e = Engine::default();
        for (name, kind) in [
            ("Visual Studio Code", APP),
            ("vsc", DIR),
            ("vsc.pdf", DOC),
            ("portable-vsc.exe", EXE),
        ] {
            e.apps.push(Hit {
                title: name.into(),
                path: name.into(),
                kind,
            });
        }
        let hits = e.run("vsc", 0, || false);
        assert_eq!(hits.len(), 4);
        assert!(hits[..2].iter().all(|h| is_app(h.kind)));
        assert!(hits[2..].iter().all(|h| !is_app(h.kind)));
    }

    #[test]
    fn indexed_executable_survives_candidate_limit_and_recent_file_bonus() {
        let root = std::env::temp_dir().join(format!("lumen-rank-{}", std::process::id()));
        let dir = root.join("Documents");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..170 {
            std::fs::write(dir.join(format!("note-{i}.pdf")), []).unwrap();
        }
        std::fs::write(dir.join("portable-notes.exe"), []).unwrap();
        let path = root.join("rank.bin");
        let e = Engine {
            index: Some(build(std::slice::from_ref(&dir), &path, |_| {}).unwrap()),
            recent: vec![Hit::from_path(dir.join("note-0.pdf").display().to_string()).unwrap()],
            ..Default::default()
        };
        for q in ["n", "no", "note"] {
            let hits = e.run(q, 0, || false);
            assert_eq!(hits[0].title, "portable-notes.exe");
            assert_eq!(hits[1].title, "note-0.pdf");
            assert_eq!(e.run(q, 2, || false)[0].title, "note-0.pdf");
        }
        drop(e);
        for i in 0..170 {
            std::fs::remove_file(dir.join(format!("note-{i}.pdf"))).unwrap();
        }
        std::fs::remove_file(dir.join("portable-notes.exe")).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn roundtrip() {
        let root = std::env::temp_dir().join(format!("lumen-test-{}", std::process::id()));
        let dir = root.join("Documents");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("Résumé.xlsx");
        std::fs::write(&f, []).unwrap();
        let path = root.join("test.bin");
        let idx = build(std::slice::from_ref(&dir), &path, |_| {}).unwrap();
        assert_eq!(idx.count, 1);
        let mut e = Engine {
            index: Some(idx),
            ..Engine::default()
        };
        assert_eq!(e.run("documents/RÉSU", 0, || false)[0].title, "Résumé.xlsx");
        assert_eq!(e.run("ls", 2, || false).len(), 1);
        e.changed.insert(f.display().to_string(), None);
        assert!(e.run("Résumé", 0, || false).is_empty());
        drop(e);
        std::fs::remove_file(f).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
