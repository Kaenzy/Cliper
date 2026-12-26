//! A small MP4 writer for H.264 + AAC packets we already have, and a reader for the few facts the
//! library needs. Saving a clip is only copying, so it takes milliseconds and loses no quality.

use crate::clock::SECOND;
use crate::ring::{Chunk, Sample, StreamConfig, VIDEO};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_NO_BUFFERING};

const VIDEO_SCALE: i64 = 90_000;
pub const AUDIO_RATE: i64 = 48_000;
/// Samples in one AAC packet.
pub const AAC_FRAME: i64 = 1024;

// ---------------------------------------------------------------------------------------------
// Box building

struct Boxes(Vec<u8>);

impl Boxes {
    fn u8(&mut self, v: u8) { self.0.push(v) }
    fn u16(&mut self, v: u16) { self.0.extend(v.to_be_bytes()) }
    fn u32(&mut self, v: u32) { self.0.extend(v.to_be_bytes()) }
    fn u64(&mut self, v: u64) { self.0.extend(v.to_be_bytes()) }
    fn bytes(&mut self, v: &[u8]) { self.0.extend_from_slice(v) }
    fn zeros(&mut self, n: usize) { self.0.resize(self.0.len() + n, 0) }

    fn boxed(&mut self, kind: &[u8; 4], body: impl FnOnce(&mut Boxes)) {
        let at = self.0.len();
        self.u32(0);
        self.bytes(kind);
        body(self);
        let size = (self.0.len() - at) as u32;
        self.0[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }

    fn full(&mut self, kind: &[u8; 4], version: u8, flags: u32, body: impl FnOnce(&mut Boxes)) {
        self.boxed(kind, |b| {
            b.u32((version as u32) << 24 | flags);
            body(b);
        });
    }

    fn matrix(&mut self) {
        for v in [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000] {
            self.u32(v);
        }
    }
}

/// Run-length list of equal values, as the stts box wants them.
#[derive(Default)]
struct Runs(Vec<(u32, u32)>);

impl Runs {
    fn push(&mut self, value: u32) {
        match self.0.last_mut() {
            Some((n, v)) if *v == value => *n += 1,
            _ => self.0.push((1, value)),
        }
    }
}

#[derive(Default)]
struct Track {
    sizes: Vec<u32>,
    keys: Vec<u32>,
    durations: Runs,
    /// (file offset, packets) for each run of neighbouring packets.
    groups: Vec<(u64, u32)>,
    /// First and latest packet time on the clip's timeline.
    first: Option<i64>,
    last: i64,
    duration: i64,
}

/// Collects packet positions and turns them into the `moov` index.
struct Index {
    config: Arc<StreamConfig>,
    origin: i64,
    tracks: Vec<Track>,
    last_track: Option<u8>,
    last_end: u64,
}

impl Index {
    fn new(config: Arc<StreamConfig>, origin: i64) -> Index {
        let tracks = (0..=config.audio.len()).map(|_| Track::default()).collect();
        Index { config, origin, tracks, last_track: None, last_end: 0 }
    }

    /// Whether a packet belongs in this file. Audio starts one packet early, because a decoder
    /// needs the previous packet to reproduce the first one cleanly.
    fn wants(&self, s: &Sample, end: i64) -> bool {
        let lead = if s.track == VIDEO { 0 } else { 2 * AAC_FRAME * SECOND / AUDIO_RATE };
        (s.track as usize) < self.tracks.len() && s.pts >= self.origin - lead && s.pts <= end
    }

    fn add(&mut self, s: &Sample, offset: u64) {
        let video = s.track == VIDEO;
        let t = &mut self.tracks[s.track as usize];
        if video {
            let at = to_scale(s.pts - self.origin, VIDEO_SCALE);
            if t.first.is_some() {
                let d = (at - t.last).max(1);
                t.durations.push(d as u32);
                t.duration += d;
            }
            t.first.get_or_insert(at);
            t.last = at;
        } else {
            t.first.get_or_insert(s.pts - self.origin);
            t.durations.push(AAC_FRAME as u32);
            t.duration += AAC_FRAME;
        }
        t.sizes.push(s.len);
        if s.key {
            t.keys.push(t.sizes.len() as u32);
        }
        match t.groups.last_mut() {
            Some(g) if self.last_track == Some(s.track) && self.last_end == offset => g.1 += 1,
            _ => t.groups.push((offset, 1)),
        }
        self.last_track = Some(s.track);
        self.last_end = offset + s.len as u64;
    }

    /// The final video frame has no successor to take its length from.
    fn close(&mut self) {
        let t = &mut self.tracks[0];
        if !t.sizes.is_empty() {
            let d = VIDEO_SCALE / self.config.fps.max(1) as i64;
            t.durations.push(d as u32);
            t.duration += d;
        }
    }

    fn seconds(&self) -> f64 {
        self.tracks[0].duration as f64 / VIDEO_SCALE as f64
    }

    fn moov(&self, base: u64, wide: bool) -> Vec<u8> {
        let movie_ms = self.tracks[0].duration * 1000 / VIDEO_SCALE;
        let mut b = Boxes(Vec::new());
        b.boxed(b"moov", |b| {
            b.full(b"mvhd", 1, 0, |b| {
                b.zeros(16); // no creation time, so shared files carry no extra information
                b.u32(1000);
                b.u64(movie_ms as u64);
                b.u32(0x10000);
                b.u16(0x100);
                b.zeros(10);
                b.matrix();
                b.zeros(24);
                b.u32(self.tracks.len() as u32 + 1);
            });
            for (i, t) in self.tracks.iter().enumerate() {
                if !t.sizes.is_empty() {
                    self.trak(b, i, t, movie_ms, base, wide);
                }
            }
        });
        b.0
    }

    fn trak(&self, b: &mut Boxes, i: usize, t: &Track, movie_ms: i64, base: u64, wide: bool) {
        let video = i == 0;
        let c = &self.config;
        b.boxed(b"trak", |b| {
            // Only the first audio track is switched on. Players would otherwise pick or mix freely.
            let flags = if i <= 1 { 7 } else { 6 };
            b.full(b"tkhd", 1, flags, |b| {
                b.zeros(16);
                b.u32(i as u32 + 1);
                b.u32(0);
                b.u64(movie_ms as u64);
                b.zeros(8);
                b.u16(0);
                b.u16(if video { 0 } else { 1 });
                b.u16(if video { 0 } else { 0x100 });
                b.u16(0);
                b.matrix();
                b.u32(if video { c.width << 16 } else { 0 });
                b.u32(if video { c.height << 16 } else { 0 });
            });
            // Lines the track up with the first video frame. The Windows AAC encoder already counts
            // its own delay in the timestamps (checked by tests/end_to_end.rs).
            let first = if video { 0 } else { t.first.unwrap_or(0) };
            let skip = to_scale(-first, AUDIO_RATE).max(0);
            let wait_ms = (first * 1000 / SECOND).max(0);
            b.boxed(b"edts", |b| {
                b.full(b"elst", 1, 0, |b| {
                    b.u32(if wait_ms > 0 { 2 } else { 1 });
                    if wait_ms > 0 {
                        b.u64(wait_ms as u64);
                        b.u64(u64::MAX);
                        b.u32(0x10000);
                    }
                    b.u64((movie_ms - wait_ms).max(0) as u64);
                    b.u64(skip as u64);
                    b.u32(0x10000);
                });
            });
            b.boxed(b"mdia", |b| {
                b.full(b"mdhd", 1, 0, |b| {
                    b.zeros(16);
                    b.u32(if video { VIDEO_SCALE } else { AUDIO_RATE } as u32);
                    b.u64(t.duration as u64);
                    b.u16(0x55C4); // language: undetermined
                    b.u16(0);
                });
                b.full(b"hdlr", 0, 0, |b| {
                    b.u32(0);
                    b.bytes(if video { b"vide" } else { b"soun" });
                    b.zeros(12);
                    b.bytes(if video { "Video" } else { &c.audio[i - 1] }.as_bytes());
                    b.u8(0);
                });
                b.boxed(b"minf", |b| {
                    if video {
                        b.full(b"vmhd", 0, 1, |b| b.zeros(8));
                    } else {
                        b.full(b"smhd", 0, 0, |b| b.zeros(4));
                    }
                    b.boxed(b"dinf", |b| {
                        b.full(b"dref", 0, 0, |b| {
                            b.u32(1);
                            b.full(b"url ", 0, 1, |_| {});
                        })
                    });
                    b.boxed(b"stbl", |b| self.stbl(b, video, t, base, wide));
                });
            });
        });
    }

    fn stbl(&self, b: &mut Boxes, video: bool, t: &Track, base: u64, wide: bool) {
        b.full(b"stsd", 0, 0, |b| {
            b.u32(1);
            if video { self.avc1(b) } else { mp4a(b) }
        });
        b.full(b"stts", 0, 0, |b| {
            b.u32(t.durations.0.len() as u32);
            for (n, d) in &t.durations.0 {
                b.u32(*n);
                b.u32(*d);
            }
        });
        if video {
            b.full(b"stss", 0, 0, |b| {
                b.u32(t.keys.len() as u32);
                t.keys.iter().for_each(|k| b.u32(*k));
            });
        }
        let mut per_group = Vec::new();
        for (i, (_, n)) in t.groups.iter().enumerate() {
            if per_group.last().is_none_or(|(_, last)| last != n) {
                per_group.push((i as u32 + 1, *n));
            }
        }
        b.full(b"stsc", 0, 0, |b| {
            b.u32(per_group.len() as u32);
            for (first, n) in &per_group {
                b.u32(*first);
                b.u32(*n);
                b.u32(1);
            }
        });
        b.full(b"stsz", 0, 0, |b| {
            b.u32(0);
            b.u32(t.sizes.len() as u32);
            t.sizes.iter().for_each(|s| b.u32(*s));
        });
        b.full(if wide { b"co64" } else { b"stco" }, 0, 0, |b| {
            b.u32(t.groups.len() as u32);
            for (off, _) in &t.groups {
                if wide { b.u64(off + base) } else { b.u32((off + base) as u32) }
            }
        });
    }

    fn avc1(&self, b: &mut Boxes) {
        let c = &self.config;
        b.boxed(b"avc1", |b| {
            b.zeros(6);
            b.u16(1);
            b.zeros(16);
            b.u16(c.width as u16);
            b.u16(c.height as u16);
            b.u32(0x48_0000);
            b.u32(0x48_0000);
            b.u32(0);
            b.u16(1);
            b.zeros(32);
            b.u16(24);
            b.u16(0xFFFF);
            b.boxed(b"avcC", |b| {
                b.u8(1);
                b.bytes(&c.sps[1..4]);
                b.u8(0xFF); // packet lengths are 4 bytes
                b.u8(0xE1);
                b.u16(c.sps.len() as u16);
                b.bytes(&c.sps);
                b.u8(1);
                b.u16(c.pps.len() as u16);
                b.bytes(&c.pps);
                if matches!(c.sps[1], 100 | 110 | 122 | 144) {
                    b.bytes(&[0xFD, 0xF8, 0xF8, 0]); // 4:2:0, 8 bit
                }
            });
            // BT.709, limited range: without this, players guess and colours look washed out.
            b.boxed(b"colr", |b| {
                b.bytes(b"nclx");
                b.u16(1);
                b.u16(1);
                b.u16(1);
                b.u8(0);
            });
        });
    }
}

fn mp4a(b: &mut Boxes) {
    b.boxed(b"mp4a", |b| {
        b.zeros(6);
        b.u16(1);
        b.zeros(8);
        b.u16(2);
        b.u16(16);
        b.zeros(4);
        b.u32((AUDIO_RATE as u32) << 16);
        b.full(b"esds", 0, 0, |b| {
            b.bytes(&[0x03, 25, 0, 0, 0]);
            b.bytes(&[0x04, 17, 0x40, 0x15, 0, 0, 0]);
            b.u32(192_000);
            b.u32(192_000);
            b.bytes(&[0x05, 2, 0x11, 0x90]); // AAC-LC, 48 kHz, stereo
            b.bytes(&[0x06, 1, 2]);
        });
    });
}

fn ftyp() -> Vec<u8> {
    let mut b = Boxes(Vec::new());
    b.boxed(b"ftyp", |b| {
        b.bytes(b"isom");
        b.u32(0x200);
        b.bytes(b"isomiso2avc1mp41");
    });
    b.0
}

fn to_scale(t: i64, scale: i64) -> i64 {
    // Rounded, so frame times never drift.
    (t * scale + SECOND / 2).div_euclid(SECOND)
}

// ---------------------------------------------------------------------------------------------
// Writing

#[derive(Clone, Debug)]
pub struct Written {
    pub path: PathBuf,
    pub seconds: f64,
    pub bytes: u64,
    /// What `probe` would find out by reading the file again.
    pub info: Info,
}

/// What the disk gets at a time.
const BLOCK: usize = 1 << 20;
/// A clip is written with one block every 8 ms at most, which is 130 MB per second.
const BEAT: Duration = Duration::from_millis(8);
/// Without the file cache, disks want whole sectors from an address that is a multiple of one.
const SECTOR: usize = 4096;

#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Sector([u8; SECTOR]);

/// A temporary file next to the target that only gets the real name once it is complete.
///
/// It is written past Windows' file cache. That takes half the processor time, leaves the memory
/// to the game, and the data is on the disk before the file gets its name.
struct Draft {
    file: File,
    tmp: PathBuf,
    path: PathBuf,
    /// There already was a file with that name, and the caller wants a new one.
    replace: bool,
    block: Vec<Sector>,
    /// Bytes waiting in `block`, and bytes that are already in the file.
    filled: usize,
    written: u64,
    /// The shortest time from one block to the next.
    beat: Duration,
    last: Instant,
    done: bool,
}

impl Draft {
    fn create(path: &Path, beat: Duration) -> io::Result<Draft> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        let tmp = path.with_file_name(name);
        // Unusual drives may insist on the file cache.
        let file = Draft::open(&tmp, FILE_FLAG_NO_BUFFERING.0).or_else(|_| Draft::open(&tmp, 0))?;
        Ok(Draft {
            file,
            tmp,
            path: path.to_path_buf(),
            replace: path.exists(),
            block: vec![Sector([0; SECTOR]); BLOCK / SECTOR],
            filled: 0,
            written: 0,
            beat,
            last: Instant::now(),
            done: false,
        })
    }

    fn open(tmp: &Path, flags: u32) -> io::Result<File> {
        // With the right to delete, nobody else can open the file in a way that forbids renaming
        // it. Virus scanners and backup programs like to look at new files.
        let access = GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0;
        File::options().write(true).access_mode(access).create(true).truncate(true).custom_flags(flags).open(tmp)
    }

    fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.block.as_mut_ptr().cast(), BLOCK) }
    }

    /// Appends `len` bytes. `read` fills a piece of the file with those from a position on.
    fn append(&mut self, len: usize, mut read: impl FnMut(usize, &mut [u8]) -> io::Result<()>) -> io::Result<()> {
        let mut done = 0;
        while done < len {
            let at = self.filled;
            let n = (BLOCK - at).min(len - done);
            read(done, &mut self.bytes()[at..at + n])?;
            self.filled += n;
            done += n;
            if self.filled == BLOCK {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.append(data.len(), |at, piece| {
            piece.copy_from_slice(&data[at..at + piece.len()]);
            Ok(())
        })
    }

    /// Hands the block to the disk. Only the last one may be incomplete.
    fn flush(&mut self) -> io::Result<()> {
        thread::sleep(self.beat.saturating_sub(self.last.elapsed()));
        self.last = Instant::now();
        let (at, len) = (self.written, self.filled.next_multiple_of(SECTOR));
        let block = unsafe { std::slice::from_raw_parts(self.block.as_ptr().cast::<u8>(), len) };
        if let Err(e) = write_at(&self.file, block, at) {
            if at > 0 || e.kind() == io::ErrorKind::StorageFull {
                return Err(e);
            }
            // The drive let us open the file like this, but cannot write it.
            self.file = Draft::open(&self.tmp, 0)?;
            write_at(&self.file, block, at)?;
        }
        self.written += self.filled as u64;
        self.filled = 0;
        Ok(())
    }

    /// Changes bytes in the first sector afterwards.
    fn patch(&mut self, at: usize, data: &[u8]) -> io::Result<()> {
        if self.written == 0 {
            self.bytes()[at..at + data.len()].copy_from_slice(data);
            return Ok(());
        }
        let mut first = Box::new(Sector([0; SECTOR]));
        self.file.seek_read(&mut first.0, 0)?;
        first.0[at..at + data.len()].copy_from_slice(data);
        write_at(&self.file, &first.0, 0)
    }

    fn finish(mut self, seconds: f64, moov: &[u8]) -> io::Result<Written> {
        if self.filled > 0 {
            self.flush()?;
        }
        // Cuts off what filled up the last sector.
        self.file.set_len(self.written)?;
        let info = parse_moov(&moov[8..]).ok_or_else(|| io::Error::other("The index is damaged"))?;
        let mut path = self.path.clone();
        let mut n = 1;
        // Somebody else may have used the name in the meantime. Their file stays.
        while !self.replace && path.exists() {
            n += 1;
            path = self.path.with_file_name(format!("{} ({n}).mp4", self.path.file_stem().unwrap_or_default().to_string_lossy()));
        }
        // From here on the video is complete, so it is kept even if it cannot get its name.
        self.done = true;
        if std::fs::rename(&self.tmp, &path).is_err() {
            // Unusual drives may want the file to be closed first.
            self.file = File::open("NUL")?;
            std::fs::rename(&self.tmp, &path)?;
        }
        Ok(Written { path, seconds, bytes: self.written, info })
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

fn write_at(file: &File, data: &[u8], at: u64) -> io::Result<()> {
    let mut done = 0;
    while done < data.len() {
        match file.seek_write(&data[done..], at + done as u64)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => done += n,
        }
    }
    Ok(())
}

/// The packets of a chunk that belong into the file, neighbours joined.
fn wanted(index: &Index, c: &Chunk, end: i64) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for s in c.samples.iter().filter(|s| index.wants(s, end)) {
        let (from, to) = (s.off as usize, (s.off + s.len) as usize);
        match out.last_mut() {
            Some(r) if r.end == from => r.end = to,
            _ => out.push(from..to),
        }
    }
    out
}

/// Writes one clip from buffered chunks. The index comes first, so it starts playing in a browser
/// before it has fully downloaded.
///
/// This usually happens in the middle of a game, so the work is spread out: a fraction of a
/// millisecond for each block, then a pause.
pub fn write_clip(path: &Path, chunks: &[Arc<Chunk>], end: i64) -> io::Result<Written> {
    let first = chunks.first().ok_or_else(|| io::Error::other("The replay buffer is still empty"))?;
    let mut index = Index::new(first.config.clone(), first.start);
    let mut pos = 0u64;
    for c in chunks {
        for s in &c.samples {
            if index.wants(s, end) {
                index.add(s, pos);
                pos += s.len as u64;
            }
        }
    }
    if index.tracks[0].sizes.is_empty() {
        return Err(io::Error::other("The replay buffer has no video yet"));
    }
    index.close();
    let ftyp = ftyp();
    let wide = pos > 0xF000_0000;
    let base = (ftyp.len() + index.moov(0, wide).len() + 16) as u64;
    let moov = index.moov(base, wide);

    let mut draft = Draft::create(path, BEAT)?;
    // Takes the space at once, so that a full disk shows right away.
    draft.file.set_len(base + pos)?;
    draft.write_all(&ftyp)?;
    draft.write_all(&moov)?;
    draft.write_all(&mdat_header(pos))?;
    for (i, c) in chunks.iter().enumerate() {
        for part in wanted(&index, c, end) {
            let mut lost = false;
            let result = draft.append(part.len(), |at, piece| c.read(part.start + at, piece).inspect_err(|_| lost = true));
            if lost && i + 1 < chunks.len() {
                // A damaged buffer file costs the time before it, but not the whole clip.
                drop(draft);
                return write_clip(path, &chunks[i + 1..], end);
            }
            result?;
        }
    }
    draft.finish(index.seconds(), &moov)
}

fn mdat_header(len: u64) -> [u8; 16] {
    let mut h = [0; 16];
    h[..4].copy_from_slice(&1u32.to_be_bytes());
    h[4..8].copy_from_slice(b"mdat");
    h[8..].copy_from_slice(&(len + 16).to_be_bytes());
    h
}

/// Writes a recording of any length while it happens.
pub struct Recording {
    draft: Draft,
    index: Option<Index>,
    pos: u64,
    base: u64,
}

impl Recording {
    pub fn create(path: &Path) -> io::Result<Recording> {
        // The packets come in at their own pace.
        let mut draft = Draft::create(path, Duration::ZERO)?;
        let ftyp = ftyp();
        draft.write_all(&ftyp)?;
        draft.write_all(&mdat_header(0))?;
        Ok(Recording { draft, index: None, pos: 0, base: ftyp.len() as u64 + 16 })
    }

    /// Returns false if the stream settings changed, which means this file has to end here.
    pub fn add(&mut self, c: &Chunk) -> io::Result<bool> {
        let index = self.index.get_or_insert_with(|| Index::new(c.config.clone(), c.start));
        if *index.config != *c.config {
            return Ok(false);
        }
        for part in wanted(index, c, i64::MAX) {
            self.draft.append(part.len(), |at, piece| c.read(part.start + at, piece))?;
        }
        for s in &c.samples {
            if index.wants(s, i64::MAX) {
                index.add(s, self.base + self.pos);
                self.pos += s.len as u64;
            }
        }
        Ok(true)
    }

    pub fn finish(self) -> io::Result<Written> {
        let Recording { mut draft, index, pos, base } = self;
        let mut index = index.ok_or_else(|| io::Error::other("Nothing was recorded"))?;
        index.close();
        let wide = base + pos > 0xF000_0000;
        let moov = index.moov(0, wide);
        draft.write_all(&moov)?;
        draft.patch(base as usize - 16, &mdat_header(pos))?;
        draft.finish(index.seconds(), &moov)
    }
}

// ---------------------------------------------------------------------------------------------
// Reading

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    /// Where the picture moves. Still scenes are stored with fewer frames.
    pub fps: f64,
    /// Times a lossless cut can start at.
    pub keyframes: Vec<f64>,
    pub audio: Vec<String>,
}

/// Reads the index of an MP4 file. Fast enough to run on every file in the library.
pub fn probe(path: &Path) -> io::Result<Info> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_string());
    let mut f = BufReader::new(File::open(path)?);
    let len = f.get_ref().metadata()?.len();
    let mut pos = 0;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0; 16];
        f.read_exact(&mut h[..8])?;
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        let mut head = 8;
        if size == 1 {
            f.read_exact(&mut h[8..])?;
            size = u64::from_be_bytes(h[8..].try_into().unwrap());
            head = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < head || size > len - pos {
            return Err(bad("damaged file"));
        }
        if &h[4..8] == b"moov" {
            if size > 256 << 20 {
                return Err(bad("index is too large"));
            }
            let mut moov = vec![0; (size - head) as usize];
            f.read_exact(&mut moov)?;
            return parse_moov(&moov).ok_or_else(|| bad("unreadable index"));
        }
        pos += size;
    }
    Err(bad("not a finished video file"))
}

/// Iterates over the boxes in `d`.
fn boxes(mut d: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(d.get(..4)?.try_into().ok()?) as usize;
        let body = d.get(8..size)?;
        let kind = &d[4..8];
        d = &d[size..];
        Some((kind, body))
    })
}

fn find<'a>(d: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(d, |d, kind| boxes(d).find(|(k, _)| k == *kind).map(|(_, b)| b))
}

fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}

/// (timescale, duration) of an mvhd or mdhd box.
fn scale_and_duration(d: &[u8]) -> Option<(f64, f64)> {
    if *d.first()? == 1 {
        let dur = (be32(d, 24)? as u64) << 32 | be32(d, 28)? as u64;
        Some((be32(d, 20)? as f64, dur as f64))
    } else {
        Some((be32(d, 12)? as f64, be32(d, 16)? as f64))
    }
}

fn parse_moov(moov: &[u8]) -> Option<Info> {
    let mut info = Info::default();
    let (scale, dur) = scale_and_duration(find(moov, &[b"mvhd"])?)?;
    info.seconds = dur / scale.max(1.0);
    for (_, trak) in boxes(moov).filter(|(k, _)| k == b"trak") {
        let hdlr = find(trak, &[b"mdia", b"hdlr"])?;
        match hdlr.get(8..12)? {
            b"vide" if info.width == 0 => {
                let tkhd = find(trak, &[b"tkhd"])?;
                let n = tkhd.len();
                info.width = be32(tkhd, n - 8)? >> 16;
                info.height = be32(tkhd, n - 4)? >> 16;
                let (scale, _) = scale_and_duration(find(trak, &[b"mdia", b"mdhd"])?)?;
                let stbl = find(trak, &[b"mdia", b"minf", b"stbl"])?;
                let durations = find(stbl, &[b"stts"])?;
                info.fps = frame_rate(durations, scale)?;
                info.keyframes = keyframes(find(stbl, &[b"stss"]), durations, scale)?;
            }
            b"soun" => {
                let name = hdlr.get(24..).unwrap_or_default();
                let name = name.split(|b| *b == 0).next().unwrap_or_default();
                info.audio.push(String::from_utf8_lossy(name).into_owned());
            }
            _ => {}
        }
    }
    (info.width > 0).then_some(info)
}

/// (number of frames, duration of each) as an stts box lists them.
fn runs(stts: &[u8]) -> impl Iterator<Item = (u32, u32)> + '_ {
    (0..be32(stts, 4).unwrap_or(0) as usize).map_while(|i| Some((be32(stts, 8 + i * 8)?, be32(stts, 12 + i * 8)?)))
}

fn frame_rate(stts: &[u8], scale: f64) -> Option<f64> {
    let mut by_duration: Vec<(u32, u32)> = runs(stts).map(|(n, d)| (d.max(1), n)).collect();
    by_duration.sort_unstable();
    let total: u64 = by_duration.iter().map(|(_, n)| *n as u64).sum();
    // The fastest tenth tells how quickly frames can follow each other in this file.
    let mut seen = 0;
    let fast = by_duration.iter().find(|(_, n)| {
        seen += *n as u64;
        seen * 10 >= total
    })?;
    // The average of all that are about as fast evens out small irregularities.
    let usual = by_duration.iter().take_while(|(d, _)| (*d as f64) < fast.0 as f64 * 1.5);
    let (time, frames) = usual.fold((0.0, 0.0), |(t, f), (d, n)| (t + *d as f64 * *n as f64, f + *n as f64));
    Some(frames * scale / time)
}

fn keyframes(stss: Option<&[u8]>, stts: &[u8], scale: f64) -> Option<Vec<f64>> {
    // Without an stss box every frame is a keyframe; that never happens for our own clips.
    let Some(stss) = stss else { return Some(vec![0.0]) };
    let mut runs = runs(stts);
    let mut out = Vec::new();
    let (mut run_first, mut run_time) = (1u64, 0u64);
    let mut run = runs.next()?;
    'keys: for i in 0..be32(stss, 4)? as usize {
        let key = be32(stss, 8 + i * 4)? as u64;
        while key >= run_first + run.0 as u64 {
            run_first += run.0 as u64;
            run_time += run.0 as u64 * run.1 as u64;
            match runs.next() {
                Some(next) => run = next,
                None => break 'keys,
            }
        }
        out.push((run_time + key.saturating_sub(run_first) * run.1 as u64) as f64 / scale);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::Ring;

    fn ring(audio: usize) -> Ring {
        frames(audio, 100)
    }

    /// Ten seconds of video with `size` bytes per frame.
    fn frames(audio: usize, size: usize) -> Ring {
        let cfg = Arc::new(StreamConfig {
            width: 1280,
            height: 720,
            fps: 60,
            sps: vec![0x67, 100, 0, 32, 1],
            pps: vec![0x68, 1],
            audio: (0..audio).map(|i| format!("Track {i}")).collect(),
        });
        let mut r = Ring::new(60 * SECOND, usize::MAX);
        for f in 0..600i64 {
            r.push_video(&cfg, &vec![f as u8; size], f * SECOND / 60, f % 60 == 0);
            for t in 0..audio {
                r.push_audio(t as u8 + 1, &[7; 20], f * AAC_FRAME * SECOND / AUDIO_RATE);
            }
        }
        r
    }

    #[test]
    fn clip_round_trips_through_the_reader() {
        let path = std::env::temp_dir().join("cliper-mp4-test.mp4");
        let r = ring(3);
        let end = 8 * SECOND;
        let w = write_clip(&path, &r.snapshot(5 * SECOND + 1), end).unwrap();
        let info = probe(&path).unwrap();
        assert_eq!((info.width, info.height), (1280, 720));
        assert_eq!(info.audio, ["Track 0", "Track 1", "Track 2"]);
        assert!((info.fps - 60.0).abs() < 0.5, "{}", info.fps);
        assert!((info.seconds - 3.0).abs() < 0.05, "{}", info.seconds);
        assert!((w.seconds - info.seconds).abs() < 0.01);
        assert_eq!(info.keyframes.len(), 4);
        assert!((info.keyframes[2] - 2.0).abs() < 0.001);
        assert!(!path.with_file_name("cliper-mp4-test.mp4.part").exists());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn still_scenes_do_not_lower_the_frame_rate() {
        // Three seconds of action at 60 frames per second, then a loading screen at 30.
        let stts = |runs: &[(u32, u32)]| {
            let head = [0, runs.len() as u32].map(u32::to_be_bytes).concat();
            [head, runs.iter().flat_map(|(n, d)| [n.to_be_bytes(), d.to_be_bytes()].concat()).collect()].concat()
        };
        let fps = |runs: &[(u32, u32)]| frame_rate(&stts(runs), 90000.0).unwrap();
        assert_eq!(fps(&[(180, 1500), (300, 3000)]).round(), 60.0);
        assert_eq!(fps(&[(1, 1500), (300, 3000)]).round(), 30.0);
        // Other programs write uneven durations.
        assert_eq!(fps(&[(100, 1400), (100, 1600), (100, 1500)]).round(), 60.0);
        assert_eq!(frame_rate(&stts(&[]), 90000.0), None);
    }

    #[test]
    fn recording_matches_a_clip_of_the_same_chunks() {
        let path = std::env::temp_dir().join("cliper-rec-test.mp4");
        let mut rec = Recording::create(&path).unwrap();
        for c in ring(1).snapshot(0) {
            assert!(rec.add(&c).unwrap());
        }
        let w = rec.finish().unwrap();
        let info = probe(&path).unwrap();
        assert!((info.seconds - 10.0).abs() < 0.05 && (w.seconds - 10.0).abs() < 0.05);
        assert_eq!(info.keyframes.len(), 10);
        std::fs::remove_file(path).unwrap();
    }

    /// A folder that does not exist yet.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cliper-mp4-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn every_byte_lands_in_its_place() {
        let dir = folder("bytes");
        // Less than a block, and several blocks with a rest. The first one has no sound at all.
        for (audio, size) in [(0, 100), (2, 7001)] {
            let chunks = frames(audio, size).snapshot(0);
            let data: Vec<u8> = chunks.iter().flat_map(|c| c.data().unwrap().into_owned()).collect();
            let clip = write_clip(&dir.join("clip.mp4"), &chunks, i64::MAX).unwrap();
            let mut rec = Recording::create(&dir.join("recording.mp4")).unwrap();
            for c in &chunks {
                assert!(rec.add(c).unwrap());
            }
            let recording = rec.finish().unwrap();
            for (w, at) in [(&clip, clip.bytes as usize - data.len()), (&recording, ftyp().len() + 16)] {
                let file = std::fs::read(&w.path).unwrap();
                assert_eq!(file.len() as u64, w.bytes);
                assert!(file[at..at + data.len()] == data, "{:?}", w.path);
                assert_eq!(probe(&w.path).unwrap(), w.info, "what is known without looking must be true");
                assert_eq!(w.info.audio.len(), audio);
            }
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "nothing else is left");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_clip_can_be_saved_during_the_first() {
        let dir = folder("twice");
        let chunks = frames(1, 7001).snapshot(0);
        let save = |name: &str| std::fs::read(write_clip(&dir.join(name), &chunks, i64::MAX).unwrap().path).unwrap();
        let (a, b) = thread::scope(|s| {
            let first = s.spawn(|| save("a.mp4"));
            (save("b.mp4"), first.join().unwrap())
        });
        assert!(a == b);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_took_the_name_meanwhile_stays() {
        let path = folder("taken").join("Game.mp4");
        let mut rec = Recording::create(&path).unwrap();
        for c in ring(1).snapshot(0) {
            rec.add(&c).unwrap();
        }
        std::fs::write(&path, b"another clip").unwrap();
        let w = rec.finish().unwrap();
        assert_eq!(w.path.file_name().unwrap(), "Game (2).mp4");
        assert!(probe(&w.path).is_ok());
        assert_eq!(std::fs::read(&path).unwrap(), b"another clip");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_full_disk_leaves_nothing_behind() {
        let dir = folder("full");
        // Claims to need fifteen terabytes.
        let mut c = Arc::into_inner(ring(0).snapshot(0).pop().unwrap()).unwrap();
        c.samples = (0..3600).map(|i| Sample { track: VIDEO, key: i == 0, pts: i * SECOND / 60, off: 0, len: u32::MAX }).collect();
        let e = write_clip(&dir.join("clip.mp4"), &[Arc::new(c)], i64::MAX).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_abandoned_recording_leaves_nothing_behind() {
        let path = std::env::temp_dir().join("cliper-abandoned.mp4");
        drop(Recording::create(&path).unwrap());
        assert!(!path.exists() && !path.with_file_name("cliper-abandoned.mp4.part").exists());
    }

    #[test]
    fn rejects_files_that_are_not_finished_videos() {
        let path = std::env::temp_dir().join("cliper-broken.mp4");
        std::fs::write(&path, b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\0").unwrap();
        assert!(probe(&path).is_err());
        std::fs::write(&path, [0xFF; 64]).unwrap();
        assert!(probe(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
