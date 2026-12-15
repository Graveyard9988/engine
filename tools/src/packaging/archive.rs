use super::*;
use anyhow::Result;
use std::io::{self, Cursor, Seek};
use zip::{ZipArchive, ZipWriter, write::FileOptions};

pub fn safe(name: &str) -> Result<()> {
    ensure!(
        !name.contains(['\\', ':'])
            && !name.chars().any(|c| c < ' ')
            && !name.split('/').any(|p| matches!(p, "" | "." | "..")),
        "invalid archive path {name:?}"
    );
    Ok(())
}
pub fn extract<R: Read + Seek>(
    source: R,
    count: usize,
    limit: u64,
    select: impl Fn(&str) -> bool,
) -> Result<Files> {
    let mut files = Files::new();
    scan(source, count, limit, select, |name, reader| {
        let mut bytes = Vec::new();
        let size = reader.read_to_end(&mut bytes)?;
        files.insert(name, bytes);
        Ok(size as u64)
    })?;
    Ok(files)
}

fn scan<R: Read + Seek>(
    source: R,
    count: usize,
    limit: u64,
    select: impl Fn(&str) -> bool,
    mut consume: impl FnMut(String, &mut dyn Read) -> io::Result<u64>,
) -> Result<BTreeSet<String>> {
    let mut z = ZipArchive::new(source)?;
    ensure!(z.len() <= count, "excessive ZIP entries");
    let mut names = BTreeSet::new();
    let mut remaining = limit;
    for i in 0..z.len() {
        let item = z.by_index(i)?;
        let name = item.name().to_owned();
        ensure!(names.insert(name.clone()), "duplicate ZIP path {name}");
        if !select(&name) {
            continue;
        }
        safe(name.strip_suffix('/').unwrap_or(&name))?;
        ensure!(
            item.unix_mode().unwrap_or_default() & 0o170000 != 0o120000,
            "symlink in ZIP"
        );
        let size = item.size();
        ensure!(size <= remaining, "unpacked size limit");
        remaining -= size;
        let read = consume(name, &mut item.take(size + 1))?;
        ensure!(read == size, "ZIP size mismatch");
    }
    Ok(names)
}
const NESTED_ENTRIES: usize = 20000;
pub fn nested(data: &[u8], limit: u64) -> Result<Files> {
    extract(Cursor::new(data), NESTED_ENTRIES, limit, |_| true)
}
pub fn inspect_nested(data: &[u8], limit: u64) -> Result<BTreeSet<String>> {
    scan(
        Cursor::new(data),
        NESTED_ENTRIES,
        limit,
        |_| true,
        |_, reader| io::copy(reader, &mut io::sink()),
    )
}
pub fn encode(files: &Files, manifest: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    let options = FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(9))
        .unix_permissions(0o444)
        .last_modified_time(zip::DateTime::default());
    if let Some(data) = manifest {
        z.start_file("engine.json", options)?;
        z.write_all(data)?;
    }
    for (name, data) in files {
        if name.ends_with('/') {
            z.add_directory(name, options.unix_permissions(0o755))?
        } else {
            z.start_file(name, options)?;
            z.write_all(data)?
        }
    }
    Ok(z.finish()?.into_inner())
}
pub fn collect(dir: &Path) -> Result<Files> {
    let mut files = Files::new();
    let mut remaining = MAX;
    ensure!(dir.is_dir(), "input directory missing");
    for e in walkdir::WalkDir::new(dir).follow_root_links(false) {
        let e = e?;
        ensure!(!reparse(&e.path().symlink_metadata()?), "link in input");
        if e.file_type().is_dir() {
            continue;
        }
        let rel = e
            .path()
            .strip_prefix(dir)?
            .to_str()
            .context("invalid UTF-8")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        safe(&rel)?;
        ensure!(files.len() < 20000, "too many files");
        let bytes = read(e.path(), remaining)?;
        remaining -= bytes.len() as u64;
        files.insert(rel, bytes);
    }
    Ok(files)
}

pub fn json(data: &[u8]) -> Result<Value> {
    use serde::{
        Deserialize, Deserializer,
        de::{self, MapAccess, SeqAccess, Visitor},
    };
    struct Unique(Value);
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            struct Node;
            impl<'de> Visitor<'de> for Node {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    write!(f, "unique JSON fields")
                }
                fn visit_bool<E>(self, v: bool) -> std::result::Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
                    Ok(Unique(Value::Null))
                }
                fn visit_str<E>(self, v: &str) -> std::result::Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_i64<E>(self, v: i64) -> std::result::Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_u64<E>(self, v: u64) -> std::result::Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_f64<E>(self, v: f64) -> std::result::Result<Unique, E> {
                    Ok(Unique(v.into()))
                }
                fn visit_map<M: MapAccess<'de>>(
                    self,
                    mut m: M,
                ) -> std::result::Result<Unique, M::Error> {
                    let mut map = serde_json::Map::new();
                    while let Some((k, Unique(v))) = m.next_entry::<String, Unique>()? {
                        if map.insert(k, v).is_some() {
                            return Err(de::Error::custom("duplicate JSON key"));
                        }
                    }
                    Ok(Unique(map.into()))
                }
                fn visit_seq<S: SeqAccess<'de>>(
                    self,
                    mut s: S,
                ) -> std::result::Result<Unique, S::Error> {
                    let mut arr = Vec::new();
                    while let Some(Unique(v)) = s.next_element()? {
                        arr.push(v)
                    }
                    Ok(Unique(arr.into()))
                }
            }
            d.deserialize_any(Node)
        }
    }
    Ok(serde_json::from_slice::<Unique>(data)?.0)
}
