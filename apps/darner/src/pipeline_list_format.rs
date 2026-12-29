//! Format of the lists of engine pipelines (`VICPSOS1`), shared by the runtime
//! reader (`pipeline_list.rs`) and the build script that validates
//! `DARNER_NATIVE_LIST`: each list is brought into the one form
//! `darner pipeline-list --carry` writes.

use std::collections::HashSet;

pub(crate) const TAG: &[u8; 8] = b"VICPSOS1";
const COMPUTE: u8 = 5;
const LAYOUT: u32 = 12;
pub(crate) const RASTERIZER: u32 = 10;

/// The length of a part's own data: D3D12's structures, without the padding of the stream they stood in. `None`: the port's reader has no such part.
fn len_of(kind: u32) -> Option<usize> {
    Some(match kind {
        8 => 328,
        9 | 13 | 14 | 16 => 4,
        RASTERIZER => 44,
        11 => 52,
        15 => 36,
        17 => 8,
        21 => 56,
        _ => return None,
    })
}

/// Bytes of a part that mean nothing: the padding inside its structure.
fn blank(kind: u32, data: &mut [u8]) {
    match kind {
        8 => (0..8).for_each(|target| data[8 + 40 * target + 37..8 + 40 * target + 40].fill(0)),
        11 | 21 => data[18..20].fill(0),
        _ => {}
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// A pipeline in the one form.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Record {
    pub(crate) bytes: Vec<u8>,
    /// So many of them name its programs.
    programs: usize,
    /// Where the rasterizer's data begins, if it has one.
    rasterizer: Option<usize>,
}

impl Record {
    /// `None`: the port's reader would refuse it, and the whole list with it.
    pub(crate) fn read(words: &[u8]) -> Option<Record> {
        let mut r = Reader(words);
        let count = r.take(1)?[0];
        let mut bytes = vec![count];
        let mut stages = HashSet::new();
        for _ in 0..count {
            let program = r.take(9)?;
            if !matches!(program[0], 0 | 1 | COMPUTE | 7) || !stages.insert(program[0]) {
                return None;
            }
            bytes.extend(program);
        }
        if stages.is_empty() || (stages.contains(&COMPUTE) && stages.len() > 1) {
            return None;
        }
        let programs = bytes.len();
        bytes.extend(r.take(1)?);
        let mut rasterizer = None;
        while !r.0.is_empty() {
            let (kind, len) = (r.word()?, r.word()? as usize);
            let mut data = r.take(len)?.to_vec();
            if kind == LAYOUT {
                layout_is_whole(&data)?;
            } else {
                let own = len_of(kind)?;
                // (As the port's reader has it.)
                if len < own || len > own.next_multiple_of(8) + 4 {
                    return None;
                }
                data.truncate(own);
                blank(kind, &mut data);
            }
            bytes.extend(kind.to_le_bytes());
            bytes.extend((data.len() as u32).to_le_bytes());
            if kind == RASTERIZER {
                rasterizer = Some(bytes.len());
            }
            bytes.extend(data);
        }
        Some(Record { bytes, programs, rasterizer })
    }

    /// The depth bias: constant, clamp and slope, the last two as they are in memory.
    pub(crate) fn bias(&self) -> Option<(u32, [u32; 2])> {
        let at = self.rasterizer? + 12;
        let [constant, clamp, slope] = [0, 4, 8].map(|n| u32::from_le_bytes(self.bytes[at + n..at + n + 4].try_into().expect("four bytes")));
        Some((constant, [clamp, slope]))
    }

    pub(crate) fn with_bias(&self, [clamp, slope]: [u32; 2]) -> Record {
        let mut other = self.clone();
        if let Some(at) = self.rasterizer {
            other.bytes[at + 16..at + 20].copy_from_slice(&clamp.to_le_bytes());
            other.bytes[at + 20..at + 24].copy_from_slice(&slope.to_le_bytes());
        }
        other
    }

    pub(crate) fn programs(&self) -> &[u8] {
        &self.bytes[..self.programs]
    }
}

fn layout_is_whole(data: &[u8]) -> Option<()> {
    let mut r = Reader(data);
    for _ in 0..r.word()? {
        let name = r.word()? as usize;
        r.take(name)?;
        r.take(24)?;
    }
    r.0.is_empty().then_some(())
}

/// The pipelines of a list, and how many of it cannot be read. (The last one may have been cut short with the run that wrote it.)
pub(crate) fn parse(data: &[u8]) -> Result<(Vec<Record>, usize), &'static str> {
    let Some(rest) = data.strip_prefix(TAG) else { return Err("no list of pipelines") };
    let (mut r, mut all, mut refused) = (Reader(rest), Vec::new(), 0);
    while let Some(words) = r.word().and_then(|len| r.take(len as usize)) {
        match Record::read(words) {
            Some(record) => all.push(record),
            None => refused += 1,
        }
    }
    Ok((all, refused))
}

/// The pipelines of a list to carry; an error if a byte of it is anything but the one form, or one stands there twice.
pub(crate) fn clean(data: &[u8]) -> Result<Vec<Record>, &'static str> {
    let (all, refused) = parse(data)?;
    let mut bytes = TAG.to_vec();
    for record in &all {
        bytes.extend((record.bytes.len() as u32).to_le_bytes());
        bytes.extend(&record.bytes);
    }
    if refused > 0 || bytes != data || !all.is_sorted_by(|a, b| a.bytes < b.bytes) {
        return Err("it is not as `darner pipeline-list --carry` makes it");
    }
    Ok(all)
}

/// How many pipelines a list to carry has; an error if it is not the clean,
/// non-empty form `darner pipeline-list --carry` writes. Used by the build
/// script for `DARNER_NATIVE_LIST` (and its tests).
#[allow(dead_code)]
pub(crate) fn validate_carry(data: &[u8]) -> Result<usize, &'static str> {
    let all = clean(data)?;
    if all.is_empty() {
        return Err("it has no pipelines");
    }
    Ok(all.len())
}
