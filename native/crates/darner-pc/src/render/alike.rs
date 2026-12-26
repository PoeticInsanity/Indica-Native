//! Whether the card reads what the processor wrote, where Direct3D 12 is somebody else's (Wine).
//!
//! Much of what a frame needs the processor writes into memory the card reads where it lies: the frames' data, and the title's own memory
//! ([`super::space`]). Windows refuses what it cannot share. Under Wine a call can succeed and the card have other memory all the same: what it
//! draws then is made of whatever lies there, and in the end it reads an address nobody has. (A player's card did the first work of a scene for
//! 689213 x 689213 groups, a number the engine had written as 16 x 1.) Nothing else in the log says so.
//!
//! So a few times in a run the card copies some bytes of each kind of memory, and they are compared with what the processor sees there. What
//! the processor changed in the meantime does not count.
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::space::{Space, buffer_desc};
use crate::d3d::err;

type Word = [u64; 2];
const EACH: u64 = size_of::<Word>() as u64;
/// Frames from the start on until the first look, and from one to the next; and how many there are.
const FIRST: u32 = 60;
const NEXT: u32 = 240;
const LOOKS: u32 = 24;

/// A stretch of 64 KiB that both see.
pub(super) struct Both {
    pub(super) what: &'static str,
    /// Where the card has it, and where the processor.
    pub(super) resource: ID3D12Resource,
    pub(super) at: u64,
    pub(super) cpu: usize,
    /// What keeps the processor's view of it there.
    pub(super) _holds: Option<ID3D12Resource>,
}

impl Both {
    fn word(&self, offset: usize) -> Word {
        // SAFETY: memory of 64 KiB that somebody keeps; others may write it meanwhile, a word at a time.
        unsafe { ((self.cpu + offset) as *const Word).read_volatile() }
    }

    /// Some place in it with something in it, for nought is what the card reads where there is nothing, too.
    fn written(&self) -> Option<(usize, Word)> {
        (0..16).map(|n| n * (4096 + 272) % 65536).map(|at| (at, self.word(at))).find(|(_, word)| *word != [0; 2])
    }
}

/// The card is asked.
struct Look {
    places: Vec<(Both, usize, Word)>,
    back: ID3D12Resource,
    fence: ID3D12Fence,
    /// (Kept until it is through.)
    _gear: (ID3D12CommandQueue, ID3D12CommandAllocator, ID3D12GraphicsCommandList),
}
// SAFETY: objects of Direct3D's, which any thread may use, and addresses that are only read.
unsafe impl Send for Look {}

impl Look {
    fn new(device: &ID3D12Device, all: Vec<Both>) -> Result<Look, String> {
        let places: Vec<_> = all.into_iter().filter_map(|b| b.written().map(|(at, word)| (b, at, word))).collect();
        let desc = buffer_desc((places.len() as u64 * EACH).max(EACH), D3D12_RESOURCE_FLAG_NONE);
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: plain creations, and copies inside buffers that live until the card is through ([`Look`]).
        unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).map_err(err("a buffer to read back"))?;
            let back = back.ok_or("no buffer to read back")?;
            let kind = D3D12_COMMAND_LIST_TYPE_COPY;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).map_err(err("a queue"))?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).map_err(err("an allocator"))?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None).map_err(err("a list"))?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(err("a fence"))?;
            for (n, (both, at, _)) in places.iter().enumerate() {
                list.CopyBufferRegion(&back, n as u64 * EACH, &both.resource, both.at + *at as u64, EACH);
            }
            list.Close().map_err(err("a list"))?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(err("a list"))?)]);
            queue.Signal(&fence, 1).map_err(err("a signal"))?;
            Ok(Look { places, back, fence, _gear: (queue, allocator, list) })
        }
    }

    /// What it found, once the card is through: a line, and how many places the card has otherwise. (Nothing to say of a device that is gone.)
    fn found(&self) -> Option<Result<(String, usize), String>> {
        // SAFETY: a plain query.
        match unsafe { self.fence.GetCompletedValue() } {
            0 => return None,
            1 => {}
            _ => return Some(Err("the device is gone".into())),
        }
        let mut at = std::ptr::null_mut();
        // SAFETY: a buffer of our own, which the card is through with.
        if let Err(e) = unsafe { self.back.Map(0, None, Some(&mut at)) } {
            return Some(Err(e.to_string()));
        }
        // By kind: places that stayed as they were, those the card has alike, and those it has nothing in.
        let mut kinds: Vec<(&str, [usize; 3])> = Vec::new();
        for (n, (both, offset, word)) in self.places.iter().enumerate() {
            if both.word(*offset) != *word {
                continue;
            }
            // SAFETY: inside the buffer.
            let card = unsafe { at.cast::<Word>().add(n).read_unaligned() };
            let k = kinds.iter().position(|(what, _)| *what == both.what).unwrap_or_else(|| {
                kinds.push((both.what, [0; 3]));
                kinds.len() - 1
            });
            let [still, alike, nought] = &mut kinds[k].1;
            *still += 1;
            *alike += usize::from(card == *word);
            *nought += usize::from(card == [0; 2]);
        }
        // SAFETY: mapped above.
        unsafe { self.back.Unmap(0, None) };
        let says = |(what, [still, alike, nought]): &(&str, [usize; 3])| match nought {
            0 => format!("{what}: {alike} of {still}"),
            n => format!("{what}: {alike} of {still} ({n} read as nothing)"),
        };
        let other = kinds.iter().map(|(_, [still, alike, _])| still - alike).sum();
        Some(Ok((kinds.iter().map(says).collect::<Vec<_>>().join("; "), other)))
    }
}

/// How far the checks of this run are.
struct Checks {
    wait: u32,
    looks: u32,
    going: Option<Look>,
}

/// A frame is over.
pub(super) fn frame(space: &Space) {
    static ALL: Mutex<Checks> = Mutex::new(Checks { wait: FIRST, looks: 0, going: None });
    if !crate::panels::on_wine() {
        return;
    }
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = all.going.as_ref().and_then(Look::found) {
        all.going = None;
        match found {
            Ok((says, 0)) if all.looks == 1 => tracing::info!("PC renderer: the card reads what the processor wrote: {says}"),
            Ok((_, 0)) => {}
            Ok((says, n)) => tracing::warn!("PC renderer: the card does not read what the processor wrote in {n} places: {says}"),
            Err(why) => tracing::info!("PC renderer: whether the card reads what the processor wrote is not known: {why}"),
        }
    }
    if all.going.is_some() || all.looks == LOOKS {
        return;
    }
    all.wait -= 1;
    if all.wait == 0 {
        (all.wait, all.looks) = (NEXT, all.looks + 1);
        match Look::new(space.device(), space.both()) {
            Ok(look) => all.going = Some(look),
            Err(why) => {
                tracing::info!("PC renderer: whether the card reads what the processor wrote is not looked at: {why}");
                all.looks = LOOKS;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::space::GRANULE;
    use super::super::testgpu::Gpu;
    use super::*;

    fn answer(look: &Look) -> (String, usize) {
        loop {
            match look.found() {
                Some(found) => return found.unwrap(),
                None => std::thread::yield_now(),
            }
        }
    }

    #[test]
    fn the_card_is_asked_for_each_kind_of_memory() {
        let Some(gpu) = Gpu::get() else { return };
        let space = Space::new(&gpu.device).expect("the space");
        let (frames, len, read) = (3u64 << 34, 300 * GRANULE, 200 * GRANULE);
        let cpu = space.arena(frames, len, GRANULE, read).expect("the arena");
        let fill = |from: u64, to: u64| {
            for at in (from..to).step_by(4096) {
                // SAFETY: inside the block, which is mapped for good.
                unsafe {
                    for more in [0, 8] {
                        ((cpu + (at + 272 * (at % GRANULE / 4096) % 4096) as usize + more) as *mut u64).write_volatile(at ^ 0x55);
                    }
                    space.written_back(cpu + at as usize, 4096);
                }
            }
        };
        fill(0, len);
        let look = Look::new(&gpu.device, space.both()).expect("a look");
        let (says, other) = answer(&look);
        println!("{says}");
        assert_eq!(other, 0, "{says}");
        assert!(says.contains("the frames' data: ") && says.contains("its copy on the card: "), "{says}");
        // The card has other memory than the processor thinks: all of it is told of.
        let both = |at: u64, seen: u64| {
            let (resource, at) = space.place(frames + at).map(|(r, at)| (r.clone(), at)).expect("a window");
            Both { what: "other memory", resource, at, cpu: cpu + seen as usize, _holds: None }
        };
        let look = Look::new(&gpu.device, vec![both(0, 0), both(3 * GRANULE, 5 * GRANULE), both(7 * GRANULE, 8 * GRANULE)]).expect("a look");
        assert_eq!(answer(&look), ("other memory: 1 of 3".into(), 2));
        // What the processor wrote meanwhile does not count.
        // SAFETY: as above.
        unsafe { (cpu as *mut u64).write_volatile(1) };
        assert_eq!(answer(&look), ("other memory: 0 of 2".into(), 2));
    }
}
