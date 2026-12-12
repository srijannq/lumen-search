use crate::platform::wide;
use bytemuck::{Pod, Zeroable};
use memmap2::Mmap;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use windows_sys::Win32::Storage::FileSystem::*;

pub const DIR: u8 = 1;
pub const EXE: u8 = 2;
pub const DOC: u8 = 3;
pub const FILE: u8 = 4;
pub const APP: u8 = 5;
pub fn kind(name: &str, dir: bool) -> u8 {
    if dir {
        return DIR;
    }
    match name.rsplit_once('.').map(|(_, s)| s).unwrap_or("") {
        "lnk" | "exe" | "appref-ms" => EXE,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "csv" | "txt" | "md" | "rtf"
        | "epub" | "odt" | "ods" | "odp" | "pages" | "one" | "ipynb" => DOC,
        _ => FILE,
    }
}

pub fn roots() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", (b'A' + i) as char);
            (unsafe { GetDriveTypeW(wide(&root).as_ptr()) } == 3).then(|| root.into())
        })
        .collect()
}

// Chunks keep construction bounded. Search reads only the rows and folded names.
// Parent paths are stored once per directory. Display names retain original casing.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Row {
    pub key: u32,
    pub parent: u32,
    pub display: u32,
    pub len: u16,
    pub kind: u8,
    pub weight: i8,
}
#[derive(Default)]
struct Block {
    rows: Vec<Row>,
    keys: Vec<u8>,
    strings: Vec<u8>,
}
const MAGIC: &[u8; 8] = b"LUMEN004";
fn push_text(buf: &mut Vec<u8>, value: &str) -> u32 {
    let off = buf.len() as u32;
    buf.extend_from_slice(value.as_bytes());
    buf.push(0);
    off
}
impl Block {
    fn write(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.rows.is_empty() {
            return Ok(());
        }
        let sizes = [
            self.rows.len() as u32,
            self.keys.len() as u32,
            self.strings.len() as u32,
        ];
        out.write_all(bytemuck::cast_slice(&sizes))?;
        out.write_all(bytemuck::cast_slice(&self.rows))?;
        out.write_all(&self.keys)?;
        out.write_all(&self.strings)?;
        out.write_all(&[0; 3][..(4 - (self.keys.len() + self.strings.len()) % 4) % 4])?;
        self.rows.clear();
        self.keys.clear();
        self.strings.clear();
        Ok(())
    }
}
pub struct Chunk<'a> {
    pub rows: &'a [Row],
    pub keys: &'a [u8],
    strings: &'a [u8],
}
impl Chunk<'_> {
    fn text(&self, i: u32) -> &str {
        let bytes = self.strings.get(i as usize..).unwrap_or_default();
        std::str::from_utf8(&bytes[..memchr::memchr(0, bytes).unwrap_or(0)]).unwrap_or("")
    }
    pub fn parent(&self, r: &Row) -> &str {
        self.text(r.parent)
    }
    pub fn display(&self, r: &Row) -> &str {
        self.text(r.display)
    }
    pub fn name(&self, r: &Row) -> &[u8] {
        self.keys
            .get(r.key as usize..r.key as usize + r.len as usize)
            .unwrap_or_default()
    }
}
pub struct Index {
    map: Mmap,
    // Keep the share restrictions in effect for the lifetime of the mapping.
    _file: File,
    offsets: Vec<usize>,
    pub count: usize,
    pub denied: usize,
}
impl Index {
    pub fn open(path: &Path) -> io::Result<Arc<Self>> {
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid catalog");
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() < 20
        {
            return Err(invalid());
        }
        // SAFETY: writes are denied while mapped. Refresh replaces the whole file.
        let map = unsafe { Mmap::map(&file)? };
        if map.get(..8) != Some(MAGIC) {
            return Err(invalid());
        }
        let mut i: usize = 8;
        let mut offsets = Vec::new();
        let mut count = 0;
        loop {
            let header = map
                .get(i..)
                .and_then(|bytes| bytes.get(..12))
                .ok_or_else(invalid)?;
            let [rows, keys, strings] = *bytemuck::from_bytes::<[u32; 3]>(header);
            if rows == 0 {
                if keys as usize != count || i + 12 != map.len() {
                    return Err(invalid());
                }
                return Ok(Arc::new(Self {
                    map,
                    _file: file,
                    offsets,
                    count,
                    denied: strings as usize,
                }));
            }
            if rows > 32768 {
                return Err(invalid());
            }
            let start = i + 12;
            let end = start
                .checked_add(rows as usize * size_of::<Row>())
                .ok_or_else(invalid)?;
            let key_end = end.checked_add(keys as usize).ok_or_else(invalid)?;
            let next = key_end
                .checked_add(strings as usize)
                .and_then(|p| p.checked_next_multiple_of(4))
                .ok_or_else(invalid)?;
            if next > map.len() {
                return Err(invalid());
            }
            // A catalog contains only filesystem items. Never let a cached row
            // impersonate an AppsFolder entry or point outside the name buffer.
            let mut expected = 0usize;
            for row in bytemuck::cast_slice::<u8, Row>(&map[start..end]) {
                if !matches!(row.kind, DIR | EXE | DOC | FILE)
                    || row.key as usize != expected
                    || row.parent >= strings
                    || row.display >= strings
                    || row.len == 0
                {
                    return Err(invalid());
                }
                expected += row.len as usize + 1;
                if expected > keys as usize || map[end + expected - 1] != 0 {
                    return Err(invalid());
                }
            }
            if expected != keys as usize || strings == 0 || map[key_end + strings as usize - 1] != 0
            {
                return Err(invalid());
            }
            offsets.push(i);
            count += rows as usize;
            i = next;
        }
    }
    pub fn chunks(&self) -> impl Iterator<Item = Chunk<'_>> {
        self.offsets.iter().map(|&p| {
            let [n, k, s] = *bytemuck::from_bytes::<[u32; 3]>(&self.map[p..p + 12]);
            let i = p + 12;
            let j = i + n as usize * size_of::<Row>();
            let q = j + k as usize;
            Chunk {
                rows: bytemuck::cast_slice(&self.map[i..j]),
                keys: &self.map[j..q],
                strings: &self.map[q..q + s as usize],
            }
        })
    }
}

pub fn weight(path: &str) -> i8 {
    let s = path.to_ascii_lowercase();
    if [
        "\\windows\\",
        "\\appdata\\",
        "\\node_modules\\",
        "\\.git\\",
        "\\programdata\\",
        "\\program files",
        "\\target\\",
        "\\.cargo\\",
    ]
    .iter()
    .any(|p| s.contains(p))
    {
        -42
    } else if [
        "\\documents",
        "\\desktop",
        "\\downloads",
        "\\onedrive",
        "\\pictures",
        "\\music",
        "\\videos",
    ]
    .iter()
    .any(|p| s.contains(p))
    {
        25
    } else {
        0
    }
}

pub fn build(
    roots: &[PathBuf],
    file: &Path,
    mut progress: impl FnMut(usize),
) -> io::Result<Arc<Index>> {
    crate::platform::publish(file, |temp| {
        write_catalog(
            roots,
            file,
            &mut progress,
            BufWriter::with_capacity(262144, temp),
        )
    })?;
    Index::open(file)
}

fn write_catalog(
    roots: &[PathBuf],
    file: &Path,
    progress: &mut impl FnMut(usize),
    mut out: BufWriter<File>,
) -> io::Result<()> {
    out.write_all(MAGIC)?;
    let mut block = Block::default();
    let mut stack = roots.iter().rev().cloned().collect::<Vec<_>>();
    let mut total = 0u32;
    let mut skipped = 0u32;
    let mut folded = String::new();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            skipped += 1;
            continue;
        };
        let path = dir.to_string_lossy();
        let score = weight(&path);
        let mut parent = None;
        for e in entries {
            let Ok(e) = e else {
                skipped += 1;
                continue;
            };
            let Ok(meta) = e.metadata() else {
                skipped += 1;
                continue;
            };
            let os = e.file_name();
            let Some(name) = os.to_str() else {
                skipped += 1;
                continue;
            };
            let is_dir = meta.is_dir();
            if is_dir {
                if name.eq_ignore_ascii_case("$Recycle.Bin")
                    || name.eq_ignore_ascii_case("System Volume Information")
                    || Some(e.path().as_path()) == file.parent()
                {
                    continue;
                }
                // Skip junctions and directory symlinks to prevent loops. Cloud placeholder
                // directories are not name surrogates and can be listed without opening files.
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                    || (!meta.is_symlink()
                        && fs::read_link(e.path()).is_err()
                        && stack.len() < 100000
                        && dir.components().count() < 128)
                {
                    stack.push(e.path())
                }
            }
            folded.clear();
            if name.is_ascii() {
                folded.push_str(name);
                folded.make_ascii_lowercase()
            } else {
                folded.push_str(&name.to_lowercase())
            }
            let row = Row {
                key: push_text(&mut block.keys, &folded),
                display: push_text(&mut block.strings, name),
                parent: *parent.get_or_insert_with(|| push_text(&mut block.strings, &path)),
                len: folded.len() as u16,
                kind: kind(&folded, is_dir),
                weight: score,
            };
            block.rows.push(row);
            total += 1;
            if block.rows.len() >= 32768 {
                block.write(&mut out)?;
                parent = None;
                progress(total as usize)
            }
        }
    }
    block.write(&mut out)?;
    out.write_all(bytemuck::cast_slice(&[0, total, skipped]))?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lumen-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn rejects_invalid_catalog_rows_and_truncation() {
        let dir = fixture("validation");
        let path = dir.join("cache.bin");
        let mut bytes = MAGIC.to_vec();
        let mut block = Block::default();
        let parent = push_text(&mut block.strings, "C:\\Documents");
        let display = push_text(&mut block.strings, "A.txt");
        let key = push_text(&mut block.keys, "a.txt");
        block.rows.push(Row {
            key,
            parent,
            display,
            len: 5,
            kind: DOC,
            weight: 0,
        });
        block.write(&mut bytes).unwrap();
        bytes.extend_from_slice(bytemuck::cast_slice(&[0u32, 1, 0]));
        fs::write(&path, &bytes).unwrap();
        assert!(Index::open(&path).is_ok());
        for len in [0, 8, 19, bytes.len() - 1] {
            fs::write(&path, &bytes[..len]).unwrap();
            assert!(Index::open(&path).is_err());
        }
        for (field, val) in [
            (std::mem::offset_of!(Row, kind), APP),
            (std::mem::offset_of!(Row, key), 1),
            (std::mem::offset_of!(Row, len), 255),
            (std::mem::offset_of!(Row, display), 255),
        ] {
            let mut invalid = bytes.clone();
            invalid[MAGIC.len() + 12 + field] = val;
            fs::write(&path, invalid).unwrap();
            assert!(Index::open(&path).is_err());
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn refresh_preserves_live_mapping_and_denies_in_place_writes() {
        let dir = fixture("refresh");
        let path = dir.join("cache.bin");
        let old = build(&[], &path, |_| {}).unwrap();
        assert!(File::options().write(true).open(&path).is_err());
        let fresh = build(&[], &path, |_| {}).unwrap();
        assert_eq!(&old.map[..8], MAGIC);
        drop((old, fresh));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
