//! What the user did to a clip in the editor: parts in any order, a crop, and a volume per track.
//! It is only a description; the recorded file never changes.

use serde::{Deserialize, Serialize};

/// A stretch of the clip, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub start: f64,
    pub end: f64,
}

/// A stretch of one sound track, and when it plays in the finished video. In between it is silent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub start: f64,
    pub end: f64,
    pub at: f64,
}

impl Sound {
    fn stops(&self) -> f64 {
        self.at + self.end - self.start
    }
}

/// The area to keep, as fractions of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edit {
    /// In playing order. Empty means the whole clip.
    pub parts: Vec<Part>,
    /// One list per track that can be mixed. Empty means that all sound goes with the picture.
    pub sounds: Vec<Vec<Sound>>,
    pub crop: Option<Crop>,
    /// One per track that can be mixed: 0 is silent, 1 unchanged, 2 twice as loud.
    pub volumes: Vec<f64>,
}

impl Edit {
    /// Removes nonsense, so that the rest of the program can rely on sensible numbers.
    pub fn tidy(mut self, seconds: f64, tracks: usize) -> Edit {
        for p in &mut self.parts {
            p.start = p.start.max(0.0);
            p.end = p.end.min(seconds);
        }
        self.parts.retain(|p| p.end - p.start >= 0.05);
        // Pieces that simply continue each other are one piece.
        self.parts.dedup_by(|next, before| {
            let joined = (next.start - before.end).abs() < 0.001;
            if joined {
                before.end = next.end;
            }
            joined
        });
        if self.parts.is_empty() {
            self.parts.push(Part { start: 0.0, end: seconds });
        }
        if !self.sounds.is_empty() {
            let together = follow(&self.parts);
            let total = self.seconds();
            let mut given = std::mem::take(&mut self.sounds).into_iter();
            self.sounds = (0..mixable(tracks)).map(|_| given.next().map_or(together.clone(), |lane| tidy_lane(lane, seconds, total))).collect();
            let same = |a: &Sound, b: &Sound| (a.start - b.start).abs() < 0.001 && (a.end - b.end).abs() < 0.001 && (a.at - b.at).abs() < 0.001;
            if self.sounds.iter().all(|l| l.len() == together.len() && l.iter().zip(&together).all(|(a, b)| same(a, b))) {
                self.sounds.clear();
            }
        }
        self.crop = self.crop.map(|c| {
            let (w, h) = (c.w.clamp(0.05, 1.0), c.h.clamp(0.05, 1.0));
            Crop { x: c.x.clamp(0.0, 1.0 - w), y: c.y.clamp(0.0, 1.0 - h), w, h }
        });
        self.crop = self.crop.filter(|c| c.w < 0.999 || c.h < 0.999);
        self.volumes.resize(mixable(tracks), 1.0);
        for v in &mut self.volumes {
            *v = if v.is_finite() { v.clamp(0.0, 2.0) } else { 1.0 };
        }
        self
    }

    pub fn seconds(&self) -> f64 {
        self.parts.iter().map(|p| p.end - p.start).sum()
    }

    pub fn changes_sound(&self) -> bool {
        !self.sounds.is_empty() || self.volumes.iter().any(|v| (v - 1.0).abs() > 0.005)
    }

    /// The sounds for a file whose picture begins earlier than wanted, as lossless cuts do.
    pub fn sounds_with_lead(&self, lead: f64) -> Vec<Vec<Sound>> {
        let begin = self.parts.first().map_or(0.0, |p| p.start);
        let mut sounds = self.sounds.clone();
        for s in sounds.iter_mut().flatten() {
            // What belongs to the first picture also belongs to the ones before it.
            if s.at < 0.001 && (s.start - begin).abs() < 0.001 && lead > 0.0 {
                s.start -= lead;
            } else {
                s.at += lead;
            }
        }
        sounds
    }

    /// One piece of the clip with the full picture can be copied without quality loss.
    pub fn is_simple(&self) -> bool {
        self.parts.len() == 1 && self.crop.is_none()
    }
}

/// The sound that belongs to the picture.
fn follow(parts: &[Part]) -> Vec<Sound> {
    let mut at = 0.0;
    let place = |p: &Part| {
        let s = Sound { start: p.start, end: p.end, at };
        at = s.stops();
        s
    };
    parts.iter().map(place).collect()
}

fn tidy_lane(mut lane: Vec<Sound>, seconds: f64, total: f64) -> Vec<Sound> {
    lane.retain(|s| s.start.is_finite() && s.end.is_finite() && s.at.is_finite());
    lane.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out: Vec<Sound> = Vec::new();
    for mut s in lane {
        // Nothing starts before the clip, before the video, or before the last sound has ended.
        let early = (-s.start).max(out.last().map_or(0.0, Sound::stops) - s.at).max(0.0);
        s.start += early;
        s.at += early;
        s.end = s.end.min(seconds).min(s.start + total - s.at);
        if s.end - s.start < 0.005 {
            continue;
        }
        match out.last_mut() {
            Some(l) if (s.at - l.stops()).abs() < 0.001 && (s.start - l.end).abs() < 0.001 => l.end = s.end,
            _ => out.push(s),
        }
    }
    out
}

/// How many tracks have their own volume. The first of several is a mix of the others.
pub fn mixable(tracks: usize) -> usize {
    if tracks > 1 { tracks - 1 } else { tracks }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonsense_is_repaired() {
        let e = Edit {
            parts: vec![Part { start: -3.0, end: 4.0 }, Part { start: 9.0, end: 99.0 }, Part { start: 5.0, end: 5.0 }],
            crop: Some(Crop { x: 0.9, y: 0.0, w: 0.5, h: 7.0 }),
            volumes: vec![f64::NAN, 9.0, 0.5, 1.0],
            ..Default::default()
        }
        .tidy(10.0, 3);
        assert_eq!(e.parts, [Part { start: 0.0, end: 4.0 }, Part { start: 9.0, end: 10.0 }]);
        assert_eq!(e.crop, Some(Crop { x: 0.5, y: 0.0, w: 0.5, h: 1.0 }));
        assert_eq!(e.volumes, [1.0, 2.0]);
        assert_eq!(e.seconds(), 5.0);
        let part = |start, end| Part { start, end };
        let split = Edit { parts: vec![part(0.0, 4.0), part(4.0, 10.0)], ..Default::default() }.tidy(10.0, 1);
        assert_eq!(split.parts, [part(0.0, 10.0)], "only split, nothing changed");
        let moved = Edit { parts: vec![part(4.0, 10.0), part(0.0, 4.0)], ..Default::default() }.tidy(10.0, 1);
        assert_eq!(moved.parts.len(), 2);
        let whole = Edit::default().tidy(10.0, 1);
        assert!(whole.is_simple() && !whole.changes_sound() && whole.seconds() == 10.0);
    }

    #[test]
    fn sounds_only_count_when_they_differ_from_the_picture() {
        let part = |start, end| Part { start, end };
        let sound = |start, end, at| Sound { start, end, at };
        let edit = |sounds| Edit { parts: vec![part(6.0, 10.0), part(0.0, 4.0)], sounds, ..Default::default() }.tidy(10.0, 3);
        let along = vec![sound(6.0, 10.0, 0.0), sound(0.0, 4.0, 4.0)];
        assert!(edit(vec![along.clone(), along.clone()]).sounds.is_empty());
        let split = vec![sound(6.0, 7.0, 0.0), sound(7.0, 10.0, 1.0), sound(0.0, 4.0, 4.0)];
        assert!(!edit(vec![split.clone(), along.clone()]).changes_sound(), "only split, nothing changed");
        assert_eq!(edit(vec![split[1..].to_vec()]).sounds, [split[1..].to_vec(), along], "a missing track goes with the picture");
        let odd = vec![sound(5.0, 99.0, 7.0), sound(-1.0, 3.0, -1.0), sound(1.0, 2.0, 2.5), sound(f64::NAN, 1.0, 0.0)];
        assert_eq!(edit(vec![odd]).sounds[0], [sound(0.0, 3.0, 0.0), sound(1.5, 2.0, 3.0), sound(5.0, 6.0, 7.0)]);
        let e = Edit { parts: vec![part(3.0, 9.0)], sounds: vec![vec![sound(3.0, 5.0, 0.0), sound(6.0, 8.0, 4.0)]], ..Default::default() }.tidy(10.0, 1);
        assert_eq!(e.sounds_with_lead(0.5), [[sound(2.5, 5.0, 0.0), sound(6.0, 8.0, 4.5)]]);
    }
}
