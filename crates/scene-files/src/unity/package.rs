//! A Unity package: a gzip-packed tar archive with a folder for each asset, named by its GUID,
//! that holds `pathname`, `asset` (not for a folder) and `asset.meta`.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use crate::{Error, Result, limits};

/// An asset of a package or project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asset {
    pub guid: String,
    /// Its path in the project, with `/`.
    pub path: String,
    /// Its file; `None` for a folder.
    pub bytes: Option<Vec<u8>>,
    pub meta: Option<Vec<u8>>,
}

const BLOCK: usize = 512;
/// Most entries in one archive.
const MAX_ENTRIES: usize = 400_000;

fn bad(why: &str) -> Error {
    Error::Invalid(format!("the Unity package is damaged: {why}"))
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(field.get(..end).unwrap_or_default()).into_owned()
}

/// A tar number: octal digits, or binary with the top bit set for a very large one.
fn number(field: &[u8]) -> Option<usize> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        return field.iter().skip(1).try_fold(0usize, |n, b| n.checked_mul(256)?.checked_add((*b).into()));
    }
    let digits = text(field);
    let digits = digits.trim();
    if digits.is_empty() { Some(0) } else { usize::from_str_radix(digits, 8).ok() }
}

/// The files of a tar archive, by path.
fn entries(tar: &[u8]) -> Result<Vec<(String, &[u8])>> {
    let mut out = Vec::new();
    let mut at = 0;
    let mut long: Option<String> = None;
    while let Some(head) = tar.get(at..at + BLOCK) {
        if head.iter().all(|&b| b == 0) {
            break;
        }
        let part = |from: usize, len: usize| head.get(from..from + len).unwrap_or_default();
        let size = number(part(124, 12)).ok_or_else(|| bad("a size can't be read"))?;
        at += BLOCK;
        let body = at.checked_add(size).and_then(|end| tar.get(at..end)).ok_or_else(|| bad("it ends too soon"))?;
        at += size.next_multiple_of(BLOCK);
        let kind = part(156, 1).first().copied().unwrap_or(0);
        match kind {
            // The next entry's long name, in GNU's way or POSIX's.
            b'L' => long = Some(text(body)),
            b'x' => {
                let records = String::from_utf8_lossy(body);
                long = records.lines().find_map(|l| l.split_once(" path=")).map(|(_, path)| path.to_string()).or(long);
            }
            0 | b'0' => {
                let prefix = if part(257, 5) == b"ustar" { text(part(345, 155)) } else { String::new() };
                let name = text(part(0, 100));
                let short = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
                out.push((long.take().unwrap_or(short), body));
                if out.len() > MAX_ENTRIES {
                    return Err(Error::Limit("the Unity package holds too many files".into()));
                }
            }
            _ => long = None,
        }
    }
    Ok(out)
}

/// The assets of a package.
pub(super) fn read(bytes: &[u8]) -> Result<Vec<Asset>> {
    let mut tar = Vec::new();
    let most = limits::MAX_BYTES as u64 * 4;
    flate2::read::MultiGzDecoder::new(bytes).take(most + 1).read_to_end(&mut tar).map_err(|_| bad("it can't be unpacked"))?;
    if tar.len() as u64 > most {
        return Err(Error::Limit("the Unity package unpacks to over 4 GB".into()));
    }
    let mut assets: BTreeMap<String, Asset> = BTreeMap::new();
    for (path, body) in entries(&tar)? {
        let path = path.trim_start_matches("./");
        let Some((guid, file)) = path.split_once('/') else { continue };
        let asset = assets.entry(guid.to_ascii_lowercase()).or_default();
        match file {
            "pathname" => {
                // A second line, when there is one, says how the package was made.
                asset.path = String::from_utf8_lossy(body).lines().next().unwrap_or_default().trim().replace('\\', "/");
            }
            "asset" => asset.bytes = Some(body.to_vec()),
            "asset.meta" => asset.meta = Some(body.to_vec()),
            _ => {}
        }
    }
    let out: Vec<Asset> = assets.into_iter().map(|(guid, a)| Asset { guid, ..a }).filter(|a| !a.path.is_empty()).collect();
    if out.is_empty() {
        return Err(Error::Invalid("this is not a Unity package: it names no assets".into()));
    }
    Ok(out)
}

fn entry(out: &mut Vec<u8>, name: &str, folder: bool, body: &[u8]) -> Result<()> {
    let mut head = [0u8; BLOCK];
    let mut put = |at: usize, value: &[u8]| {
        if let Some(field) = head.get_mut(at..at + value.len()) {
            field.copy_from_slice(value);
        }
    };
    // The size has eleven octal digits.
    if name.len() > 100 || body.len() as u64 >= 1 << 33 {
        return Err(Error::Limit("an asset is too large for a Unity package".into()));
    }
    put(0, name.as_bytes());
    put(100, if folder { b"0000755\0" } else { b"0000644\0" });
    put(108, b"0000000\0");
    put(116, b"0000000\0");
    put(124, format!("{:011o}\0", body.len()).as_bytes());
    // No time, so that the same scene gives the same file.
    put(136, b"00000000000\0");
    put(148, b"        ");
    put(156, if folder { b"5" } else { b"0" });
    put(257, b"ustar\x0000");
    let sum: u32 = head.iter().map(|&b| u32::from(b)).sum();
    if let Some(field) = head.get_mut(148..156) {
        field.copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }
    out.extend(head);
    out.extend(body);
    out.resize(out.len().next_multiple_of(BLOCK), 0);
    Ok(())
}

/// A package of these assets.
pub(super) fn write(assets: &[Asset]) -> Result<Vec<u8>> {
    let mut tar = Vec::new();
    for asset in assets {
        entry(&mut tar, &format!("{}/", asset.guid), true, &[])?;
        if let Some(bytes) = &asset.bytes {
            entry(&mut tar, &format!("{}/asset", asset.guid), false, bytes)?;
        }
        if let Some(meta) = &asset.meta {
            entry(&mut tar, &format!("{}/asset.meta", asset.guid), false, meta)?;
        }
        entry(&mut tar, &format!("{}/pathname", asset.guid), false, asset.path.as_bytes())?;
    }
    tar.resize(tar.len() + 2 * BLOCK, 0);
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    out.write_all(&tar).and_then(|()| out.finish()).map_err(|e| Error::Invalid(e.to_string()))
}
