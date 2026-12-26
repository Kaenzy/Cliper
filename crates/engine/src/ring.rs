//! The replay buffer. Encoded packets are grouped into chunks that each start with a keyframe
//! (about one second). Old chunks fall out of the back; when the RAM budget is exceeded, the
//! oldest chunks in memory move to temporary files that Windows deletes by itself on exit.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const VIDEO: u8 = 0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub track: u8,
    pub key: bool,
    pub pts: i64,
    pub off: u32,
    pub len: u32,
}

/// Everything a player needs to know about the packets in a chunk.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// Audio track names. Index 0 is container track 1.
    pub audio: Vec<String>,
}

pub struct Segment {
    file: File,
}

enum Store {
    Mem(Vec<u8>),
    Disk { seg: Arc<Segment>, off: u64, len: usize },
}

pub struct Chunk {
    pub config: Arc<StreamConfig>,
    pub samples: Vec<Sample>,
    pub start: i64,
    pub end: i64,
    store: Store,
}

impl Chunk {
    pub fn data(&self) -> io::Result<Cow<'_, [u8]>> {
        match &self.store {
            Store::Mem(v) => Ok(Cow::Borrowed(v)),
            Store::Disk { len, .. } => {
                let mut buf = vec![0; *len];
                self.read(0, &mut buf)?;
                Ok(Cow::Owned(buf))
            }
        }
    }

    /// Fills `buf` with the data that starts at `at`.
    pub fn read(&self, at: usize, buf: &mut [u8]) -> io::Result<()> {
        match &self.store {
            Store::Mem(v) => buf.copy_from_slice(&v[at..at + buf.len()]),
            Store::Disk { seg, off, .. } => {
                let mut done = 0;
                while done < buf.len() {
                    let n = seg.file.seek_read(&mut buf[done..], off + (at + done) as u64)?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    done += n;
                }
            }
        }
        Ok(())
    }

    fn mem_len(&self) -> usize {
        match &self.store {
            Store::Mem(v) => v.len(),
            Store::Disk { .. } => 0,
        }
    }

    pub fn len(&self) -> usize {
        match &self.store {
            Store::Mem(v) => v.len(),
            Store::Disk { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

struct Open {
    config: Arc<StreamConfig>,
    samples: Vec<Sample>,
    data: Vec<u8>,
    start: i64,
    end: i64,
}

impl Open {
    fn seal(self) -> Chunk {
        Chunk {
            config: self.config,
            samples: self.samples,
            start: self.start,
            end: self.end,
            store: Store::Mem(self.data),
        }
    }
}

pub struct Ring {
    chunks: VecDeque<Arc<Chunk>>,
    open: Option<Open>,
    keep: i64,
    budget: usize,
    mem: usize,
    total: usize,
    last_chunk_size: usize,
}

impl Ring {
    pub fn new(keep: i64, budget: usize) -> Ring {
        Ring { chunks: VecDeque::new(), open: None, keep, budget, mem: 0, total: 0, last_chunk_size: 0 }
    }

    pub fn set_keep(&mut self, keep: i64) {
        self.keep = keep;
        self.evict();
    }

    /// Adds a video packet. Returns the chunk that this keyframe completed, if any.
    pub fn push_video(&mut self, config: &Arc<StreamConfig>, data: &[u8], pts: i64, key: bool) -> Option<Arc<Chunk>> {
        let mut sealed = None;
        if key {
            sealed = self.seal();
            // The previous chunk is the best guess for the next one, so the buffer rarely regrows.
            let cap = self.last_chunk_size + self.last_chunk_size / 8 + data.len();
            self.open = Some(Open {
                config: config.clone(),
                samples: Vec::with_capacity(256),
                data: Vec::with_capacity(cap),
                start: pts,
                end: pts,
            });
        }
        // Packets before the first keyframe cannot be decoded, so they are not kept.
        if let Some(open) = &mut self.open {
            open.end = open.end.max(pts);
            Self::append(open, VIDEO, data, pts, key);
        }
        sealed
    }

    pub fn push_audio(&mut self, track: u8, data: &[u8], pts: i64) {
        if let Some(open) = &mut self.open {
            Self::append(open, track, data, pts, true);
        }
    }

    fn append(open: &mut Open, track: u8, data: &[u8], pts: i64, key: bool) {
        let off = open.data.len() as u32;
        open.data.extend_from_slice(data);
        open.samples.push(Sample { track, key, pts, off, len: data.len() as u32 });
    }

    /// Closes the chunk being filled so it can be written out.
    pub fn seal(&mut self) -> Option<Arc<Chunk>> {
        let mut open = self.open.take()?;
        self.last_chunk_size = open.data.len();
        open.data.shrink_to_fit();
        let chunk = Arc::new(open.seal());
        self.mem += chunk.len();
        self.total += chunk.len();
        self.chunks.push_back(chunk.clone());
        self.evict();
        Some(chunk)
    }

    fn evict(&mut self) {
        let Some(newest) = self.chunks.back().map(|c| c.end) else { return };
        // A chunk can go once the one after it already covers the whole kept period.
        while self.chunks.len() > 1 && self.chunks[1].start <= newest - self.keep {
            let old = self.chunks.pop_front().unwrap();
            self.mem -= old.mem_len();
            self.total -= old.len();
        }
    }

    /// Bytes in RAM and in total.
    pub fn usage(&self) -> (usize, usize) {
        let open = self.open.as_ref().map_or(0, |o| o.data.len());
        (self.mem + open, self.total + open)
    }

    /// How much time is available to save, in 100 ns units.
    pub fn filled(&self) -> i64 {
        let start = self.chunks.front().map(|c| c.start).or(self.open.as_ref().map(|o| o.start));
        let end = self.open.as_ref().map(|o| o.end).or(self.chunks.back().map(|c| c.end));
        match (start, end) {
            (Some(s), Some(e)) => (e - s).min(self.keep),
            _ => 0,
        }
    }

    /// Chunks covering `from..`, including a copy of the one still being filled. Only chunks that
    /// share the newest stream settings are returned, because one MP4 track cannot mix them.
    pub fn snapshot(&self, from: i64) -> Vec<Arc<Chunk>> {
        let mut all: Vec<Arc<Chunk>> = self.chunks.iter().cloned().collect();
        if let Some(o) = &self.open {
            all.push(Arc::new(Chunk {
                config: o.config.clone(),
                samples: o.samples.clone(),
                start: o.start,
                end: o.end,
                store: Store::Mem(o.data.clone()),
            }));
        }
        let Some(last) = all.last() else { return all };
        let config = last.config.clone();
        let same = all.iter().rposition(|c| *c.config != *config).map_or(0, |i| i + 1);
        let first = start_chunk(&all[same..], from) + same;
        all.split_off(first)
    }

    /// The oldest in-memory chunks to move to disk, if the RAM budget is exceeded.
    fn over_budget(&self) -> Vec<Arc<Chunk>> {
        if self.mem <= self.budget {
            return Vec::new();
        }
        // Free an eighth extra, so that the disk is busy now and then rather than all the time.
        let goal = self.mem - self.budget + self.budget / 8;
        let mut freed = 0;
        let mut out = Vec::new();
        for c in &self.chunks {
            if freed >= goal {
                break;
            }
            if c.mem_len() > 0 {
                freed += c.mem_len();
                out.push(c.clone());
            }
        }
        out
    }

    fn replace(&mut self, old: &Arc<Chunk>, new: Arc<Chunk>) {
        if let Some(slot) = self.chunks.iter_mut().find(|c| Arc::ptr_eq(c, old)) {
            self.mem -= old.mem_len();
            *slot = new;
        }
    }
}

/// The last chunk that starts at or before `from`, so a clip is never shorter than requested.
pub fn start_chunk(chunks: &[Arc<Chunk>], from: i64) -> usize {
    chunks.iter().rposition(|c| c.start <= from).unwrap_or(0)
}

/// Moves chunks to disk. Runs on its own thread so capture never waits for a slow drive.
pub struct Spiller {
    dir: PathBuf,
    seg: Option<(Arc<Segment>, u64)>,
    count: u32,
}

const SEGMENT_SIZE: u64 = 64 << 20;
/// Written at a time, with a pause after it. A game that needs every processor would show sixteen
/// megabytes in one go as a longer frame.
const STEP: usize = 1 << 20;
const PAUSE: Duration = Duration::from_millis(5);

impl Spiller {
    pub fn new(dir: &Path) -> Spiller {
        Spiller { dir: dir.to_path_buf(), seg: None, count: 0 }
    }

    pub fn run(&mut self, ring: &std::sync::Mutex<Ring>) -> io::Result<()> {
        let victims = ring.lock().unwrap().over_budget();
        for c in victims {
            let Store::Mem(data) = &c.store else { continue };
            if self.seg.as_ref().is_none_or(|(_, pos)| *pos >= SEGMENT_SIZE) {
                self.seg = Some((Arc::new(self.create()?), 0));
            }
            let (seg, pos) = self.seg.as_mut().unwrap();
            let mut done = 0;
            while done < data.len() {
                let step = &data[done..data.len().min(done + STEP)];
                done += seg.file.seek_write(step, *pos + done as u64)?;
                std::thread::sleep(PAUSE);
            }
            let moved = Chunk {
                config: c.config.clone(),
                samples: c.samples.clone(),
                start: c.start,
                end: c.end,
                store: Store::Disk { seg: seg.clone(), off: *pos, len: data.len() },
            };
            *pos += data.len() as u64;
            ring.lock().unwrap().replace(&c, Arc::new(moved));
        }
        Ok(())
    }

    fn create(&mut self) -> io::Result<Segment> {
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        const TEMPORARY: u32 = 0x100;
        std::fs::create_dir_all(&self.dir)?;
        self.count += 1;
        let path = self.dir.join(format!("replay-{}-{}.tmp", std::process::id(), self.count));
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(DELETE_ON_CLOSE)
            .attributes(TEMPORARY)
            .open(path)?;
        Ok(Segment { file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::SECOND;
    use std::sync::Mutex;

    fn config(width: u32) -> Arc<StreamConfig> {
        Arc::new(StreamConfig { width, height: 720, fps: 30, sps: vec![1], pps: vec![2], audio: vec!["Mix".into()] })
    }

    /// Pushes `secs` one-second chunks of 30 frames of `size` bytes, starting at second `from`.
    fn fill(ring: &mut Ring, cfg: &Arc<StreamConfig>, from: i64, secs: i64, size: usize) {
        for s in from..from + secs {
            for f in 0..30 {
                let pts = s * SECOND + f * SECOND / 30;
                ring.push_video(cfg, &vec![s as u8; size], pts, f == 0);
                ring.push_audio(1, &[0xAA; 4], pts);
            }
        }
    }

    #[test]
    fn keeps_at_least_the_requested_time_and_drops_the_rest() {
        let mut r = Ring::new(10 * SECOND, usize::MAX);
        fill(&mut r, &config(1280), 0, 60, 10);
        let first = r.chunks.front().unwrap().start;
        let end = r.chunks.back().unwrap().end;
        assert!(end - first >= 10 * SECOND);
        assert!(end - first < 12 * SECOND);
    }

    #[test]
    fn drops_packets_before_the_first_keyframe() {
        let mut r = Ring::new(SECOND, usize::MAX);
        r.push_video(&config(1280), &[1], 0, false);
        r.push_audio(1, &[1], 0);
        assert!(r.snapshot(0).is_empty());
    }

    #[test]
    fn snapshot_starts_on_the_keyframe_before_the_requested_time() {
        let mut r = Ring::new(60 * SECOND, usize::MAX);
        fill(&mut r, &config(1280), 0, 20, 10);
        let snap = r.snapshot(12 * SECOND + SECOND / 2);
        assert_eq!(snap[0].start, 12 * SECOND);
        assert!(snap[0].samples[0].key);
        assert_eq!(snap.last().unwrap().start, 19 * SECOND, "the unfinished second is included");
        assert_eq!(r.snapshot(-5)[0].start, 0, "asking for too much returns everything");
    }

    #[test]
    fn never_mixes_different_stream_settings_in_one_clip() {
        let mut r = Ring::new(60 * SECOND, usize::MAX);
        fill(&mut r, &config(1280), 0, 5, 10);
        fill(&mut r, &config(1920), 5, 5, 10);
        let snap = r.snapshot(0);
        assert_eq!(snap[0].start, 5 * SECOND);
        assert!(snap.iter().all(|c| c.config.width == 1920));
    }

    #[test]
    fn spills_to_disk_and_reads_back_the_same_bytes() {
        let dir = std::env::temp_dir().join("cliper-ring-test");
        let budget = 200_000;
        let ring = Mutex::new(Ring::new(60 * SECOND, budget));
        let mut spiller = Spiller::new(&dir);
        let cfg = config(1280);
        for s in 0..40 {
            fill(&mut ring.lock().unwrap(), &cfg, s, 1, 1000);
            spiller.run(&ring).unwrap();
        }
        let r = ring.lock().unwrap();
        let (mem, total) = r.usage();
        assert!(mem <= budget + 40_000, "{mem} bytes still in RAM");
        assert!(total > 1_000_000, "nothing was lost");
        for c in r.snapshot(0) {
            let data = c.data().unwrap();
            for s in c.samples.iter().filter(|s| s.track == VIDEO) {
                let want = (s.pts / SECOND) as u8;
                assert!(data[s.off as usize..(s.off + s.len) as usize].iter().all(|b| *b == want));
            }
        }
        drop(r);
        drop(ring);
        drop(spiller);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "temporary files clean up after themselves");
    }

    #[test]
    fn clips_come_out_of_the_disk_as_they_went_in() {
        let dir = std::env::temp_dir().join("cliper-ring-clip-test");
        let cfg = Arc::new(StreamConfig { sps: vec![0x67, 100, 0, 32], ..(*config(1280)).clone() });
        let (memory, disk) = (Mutex::new(Ring::new(60 * SECOND, usize::MAX)), Mutex::new(Ring::new(60 * SECOND, 100_000)));
        let mut spiller = Spiller::new(&dir);
        for s in 0..20 {
            fill(&mut memory.lock().unwrap(), &cfg, s, 1, 10_007);
            fill(&mut disk.lock().unwrap(), &cfg, s, 1, 10_007);
            spiller.run(&disk).unwrap();
        }
        let clip = |ring: &Mutex<Ring>, name: &str| {
            let w = crate::mp4::write_clip(&dir.join(name), &ring.lock().unwrap().snapshot(3 * SECOND), i64::MAX).unwrap();
            (w.seconds.round(), std::fs::read(&w.path).unwrap())
        };
        assert!(clip(&memory, "a.mp4") == clip(&disk, "b.mp4"));

        // A damaged buffer file costs the time up to the damage, but not the rest of the clip.
        let whole = clip(&disk, "b.mp4").0;
        for c in disk.lock().unwrap().snapshot(0).iter().filter(|c| c.start < 10 * SECOND) {
            let Store::Disk { seg, off, .. } = &c.store else { panic!("still in memory") };
            seg.file.set_len(off + 5000).unwrap();
        }
        let rest = clip(&disk, "c.mp4").0;
        assert!(rest > 0.0 && rest < whole, "{rest} of {whole} seconds are left");
        assert!(!dir.join("c.mp4.part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
