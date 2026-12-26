//! Decides which of the game's pictures are copied.

#[derive(Default)]
pub struct Pace {
    last_seen: i64,
    /// When the game got control back after showing its last picture.
    last_shown: i64,
    /// The longest it drew one lately. Falls by an eighth with every picture.
    longest: i64,
    last_taken: i64,
}

impl Pace {
    /// Whether the picture finished at `now` is wanted. `grid` is any moment at which the recorder
    /// wants one, and the others follow at `interval`.
    pub fn due(&mut self, now: i64, grid: i64, interval: i64) -> bool {
        let gap = now - self.last_seen;
        self.last_seen = now;
        // The second of two swaps in one frame, which may show an old picture. Only the time between
        // them tells: the first swap itself can take long when the chip is busy. Less than a tenth of a
        // millisecond is no time to draw anything, unless this game always is that quick.
        let drawn = now - self.last_shown;
        self.longest = drawn.max(self.longest - self.longest / 8);
        let double = drawn < self.longest / 4 && drawn < interval / 160;
        if double || now - self.last_taken < interval / 2 {
            return false;
        }
        // A game about as slow as the recording: a fixed grid would miss a picture whenever two fall
        // into the same step, so every one counts.
        let slow = gap > interval / 4 * 3;
        let step = now - (now - grid).rem_euclid(interval);
        let due = slow || self.last_taken < step;
        if due {
            self.last_taken = now;
        }
        due
    }

    /// The picture is on its way to the screen, and the game goes on at `now`.
    pub fn shown(&mut self, now: i64) {
        self.last_shown = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 10_000_000;

    /// When a game at this rate gets its pictures copied, in ten seconds of a 60 fps recording.
    fn copies(fps: i64, jitter: i64, swaps: i64) -> Vec<i64> {
        busy_copies(fps, jitter, swaps, 0)
    }

    /// The same if every swap takes `busy`.
    fn busy_copies(fps: i64, jitter: i64, swaps: i64, busy: i64) -> Vec<i64> {
        let mut p = Pace::default();
        let mut taken = Vec::new();
        for i in 1..=fps * 10 {
            let t = SECOND + i * SECOND / fps + (i * 7919 % 13 - 6) * jitter / 6;
            for t in (0..swaps).map(|s| t + s * (busy + 50)) {
                if p.due(t, 12345, SECOND / 60) {
                    taken.push(t);
                }
                p.shown(t + busy);
            }
        }
        taken
    }

    #[test]
    fn takes_sixty_of_many() {
        for fps in [100, 144, 200, 400, 1000, 5000] {
            assert!((598..=602).contains(&copies(fps, 0, 1).len()), "{fps} fps");
        }
    }

    #[test]
    fn misses_nothing_in_a_slow_game() {
        for fps in [20, 30, 59, 60, 61] {
            assert_eq!(copies(fps, 15_000, 1).len() as i64, fps * 10, "{fps} fps");
        }
    }

    /// Between the two, some pictures are surplus, but the recording never goes without a new one.
    #[test]
    fn leaves_no_gap_in_between() {
        for fps in 62..150 {
            let taken = copies(fps, 15_000, 1);
            let longest = taken.windows(2).map(|w| w[1] - w[0]).max().unwrap();
            assert!(taken.len() >= 598 && longest < SECOND / 60 * 2, "{fps} fps: {} copies, gap {longest}", taken.len());
        }
    }

    /// After a pause, very quick pictures look like second swaps, but only for a moment.
    #[test]
    fn recovers_from_a_pause() {
        let mut p = Pace::default();
        let taken = |p: &mut Pace, from: i64| (0..1000).filter(|i| {
            let t = from + i * SECOND / 1000;
            let due = p.due(t, 12345, SECOND / 60);
            p.shown(t);
            due
        }).count();
        taken(&mut p, SECOND);
        assert!(taken(&mut p, 9 * SECOND) >= 59);
    }

    /// After a stall a game catches up and draws much quicker than usual for a while.
    #[test]
    fn sees_double_swaps_while_catching_up() {
        let mut p = Pace::default();
        let mut t = SECOND;
        for i in 0..400 {
            t += if (200..210).contains(&i) { 1_000 } else { 45_000 };
            p.due(t, 12345, SECOND / 60);
            p.shown(t + 2_000);
            t += 2_300;
            assert!(!p.due(t, 12345, SECOND / 60), "picture {i}");
            p.shown(t + 2_000);
        }
    }

    #[test]
    fn counts_a_double_swap_once() {
        for fps in [60, 200, 1000] {
            let taken = copies(fps, 0, 2);
            assert!((598..=602).contains(&taken.len()), "{fps} fps");
            assert!(taken == copies(fps, 0, 1), "{fps} fps: always the first one");
        }
        // Each swap takes two of the five milliseconds that a picture has.
        let busy = SECOND / 500;
        assert_eq!(busy_copies(200, 0, 2, busy), busy_copies(200, 0, 1, busy));
    }
}
