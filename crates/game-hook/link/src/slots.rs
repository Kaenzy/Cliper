//! The textures in rotation. Each belongs to exactly one side at a time, so the recorder never sees a
//! half-drawn picture and neither side ever waits for the other.

use crate::Block;
use std::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering::*};

/// Four are enough while the graphics chip keeps up: one being recorded, one still being read by the
/// recorder's chip, one finished, one being drawn. When the chip is the bottleneck, the driver lets
/// the game run about three pictures ahead, and every copy waits just as long. Measured at 60 fps:
/// four textures lose half of the pictures then, six a fifth, eight none. The later ones are only
/// touched when the earlier ones are in use.
pub const SLOTS: usize = 8;

const FREE: u32 = 0;
/// The game is issuing the copy.
const DRAWING: u32 = 1;
/// The graphics chip still has to carry it out.
const PENDING: u32 = 2;
const READY: u32 = 3;
/// In use by the recorder.
const HELD: u32 = 4;

#[repr(C)]
pub struct Slot {
    /// One of the values above, plus the generation. A late change to a texture that was replaced
    /// meanwhile then simply fails.
    state: AtomicU32,
    /// Windows' handle for sharing the texture.
    pub texture: AtomicU64,
    /// Counts up with every picture.
    pub number: AtomicU64,
}

fn word(generation: u32, state: u32) -> u32 {
    generation << 3 | state
}

impl Slot {
    fn change(&self, generation: u32, from: u32, to: u32) -> bool {
        self.state.compare_exchange(word(generation, from), word(generation, to), AcqRel, Relaxed).is_ok()
    }

    fn is(&self, generation: u32, state: u32) -> bool {
        self.state.load(Acquire) == word(generation, state)
    }
}

impl Block {
    // The game's side.

    /// Announces new textures. Nothing of the old ones is touched afterwards.
    pub fn replace(&self, session: u32, size: (u32, u32), adapter: u64, textures: [u64; SLOTS]) -> u32 {
        let generation = self.generation.load(Relaxed) | 1;
        self.generation.store(generation, SeqCst);
        fence(SeqCst);
        let next = generation.wrapping_add(1);
        self.width.store(size.0, Relaxed);
        self.height.store(size.1, Relaxed);
        self.adapter.store(adapter, Relaxed);
        for (slot, texture) in self.slots.iter().zip(textures) {
            slot.texture.store(texture, Relaxed);
            slot.number.store(0, Relaxed);
            slot.state.store(word(next, FREE), Relaxed);
        }
        self.ready.store(session, Relaxed);
        self.generation.store(next, SeqCst);
        next
    }

    /// The textures are gone. The recorder keeps showing its last picture until new ones come.
    pub fn withdraw(&self) {
        self.generation.fetch_or(1, SeqCst);
    }

    /// A texture to draw into. The newest finished picture is never overwritten.
    pub fn claim(&self, generation: u32) -> Option<usize> {
        if let Some(i) = self.slots.iter().position(|s| s.change(generation, FREE, DRAWING)) {
            return Some(i);
        }
        let ready = |s: &Slot| s.is(generation, READY).then(|| s.number.load(Relaxed));
        let newest = self.slots.iter().filter_map(ready).max()?;
        self.slots.iter().position(|s| ready(s).is_some_and(|n| n < newest) && s.change(generation, READY, DRAWING))
    }

    /// The copy is on its way to the graphics chip.
    pub fn sent(&self, generation: u32, i: usize, number: u64) {
        self.slots[i].number.store(number, Relaxed);
        self.slots[i].change(generation, DRAWING, PENDING);
    }

    /// The graphics chip has finished all pictures up to this number.
    pub fn finished(&self, generation: u32, number: u64) {
        for s in &self.slots {
            if s.is(generation, PENDING) && s.number.load(Relaxed) <= number {
                s.change(generation, PENDING, READY);
            }
        }
    }

    // The recorder's side.

    /// Takes a finished picture newer than `last`, and gives older ones back. If there are two or
    /// more, it is the second newest: the newest stays as a cushion. Without it, a game running at
    /// the speed of the recording would lose pictures whenever they are finished just when the
    /// recorder looks, because it then finds none and two in turn.
    pub fn take(&self, generation: u32, last: u64) -> Option<(usize, u64)> {
        let ready = |s: &Slot| s.is(generation, READY).then(|| s.number.load(Relaxed));
        let (mut newest, mut second) = (None, None);
        for (i, s) in self.slots.iter().enumerate() {
            let Some(n) = ready(s).filter(|n| *n > last) else { continue };
            if newest.is_none_or(|(_, m)| n > m) {
                second = newest.replace((i, n));
            } else if second.is_none_or(|(_, m)| n > m) {
                second = Some((i, n));
            }
        }
        let (i, number) = second.or(newest)?;
        if !self.slots[i].change(generation, READY, HELD) {
            return None;
        }
        for s in &self.slots {
            if ready(s).is_some_and(|n| n < number) {
                s.change(generation, READY, FREE);
            }
        }
        Some((i, number))
    }

    pub fn give_back(&self, generation: u32, i: usize) {
        self.slots[i].change(generation, HELD, FREE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> (Box<Block>, u32) {
        let b: Box<Block> = unsafe { Box::new(std::mem::zeroed()) };
        let g = b.replace(1, (4, 4), 7, std::array::from_fn(|i| i as u64));
        (b, g)
    }

    #[test]
    fn hands_over_only_finished_pictures() {
        let (b, g) = block();
        let i = b.claim(g).unwrap();
        assert_eq!(b.take(g, 0), None);
        b.sent(g, i, 1);
        assert_eq!(b.take(g, 0), None);
        b.finished(g, 1);
        assert_eq!(b.take(g, 0), Some((i, 1)));
        assert_eq!(b.take(g, 0), None, "a picture is handed over once");
    }

    #[test]
    fn never_draws_into_a_picture_in_use() {
        let (b, g) = block();
        let mut held = Vec::new();
        for n in 1..=2 {
            let i = b.claim(g).unwrap();
            b.sent(g, i, n);
            b.finished(g, n);
            held.push(b.take(g, n - 1).unwrap().0);
        }
        for n in 3..100 {
            let i = b.claim(g).unwrap();
            assert!(!held.contains(&i));
            b.sent(g, i, n);
            b.finished(g, n);
        }
        assert_eq!(b.take(g, 2).unwrap().1, 98, "never more than one behind");
        assert_eq!(b.take(g, 98).unwrap().1, 99);
    }

    #[test]
    fn evens_out_irregular_pictures() {
        let (b, g) = block();
        let (mut n, mut last, mut held) = (0, 0, None);
        // None and two in turn, for a recorder that looks once each time.
        for round in 0..100 {
            for _ in 0..round % 2 * 2 {
                n += 1;
                let i = b.claim(g).unwrap();
                b.sent(g, i, n);
                b.finished(g, n);
            }
            if let Some(i) = held.take() {
                b.give_back(g, i);
            }
            if let Some((i, number)) = b.take(g, last) {
                assert_eq!(number, last + 1, "lost a picture");
                (held, last) = (Some(i), number);
            }
        }
        assert_eq!(last, 99);
    }

    #[test]
    fn runs_out_instead_of_overwriting() {
        let (b, g) = block();
        for n in 1..=SLOTS as u64 {
            let i = b.claim(g).unwrap();
            b.sent(g, i, n);
        }
        assert_eq!(b.claim(g), None);
    }

    #[test]
    fn ignores_late_changes_to_replaced_textures() {
        let (b, old) = block();
        let i = b.claim(old).unwrap();
        b.sent(old, i, 5);
        b.withdraw();
        let new = b.replace(1, (8, 8), 7, std::array::from_fn(|i| i as u64));
        b.finished(old, 5);
        b.give_back(old, i);
        assert_eq!((b.take(old, 0), b.take(new, 0)), (None, None));
        assert_ne!(old, new);
    }
}
