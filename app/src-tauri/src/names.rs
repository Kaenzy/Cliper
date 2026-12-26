//! File names for clips: `Counter-Strike 2 – 2026-01-31 21-04-33.mp4`.

use std::path::{Path, PathBuf};

pub fn clip_name(game: &str, t: [u16; 6]) -> String {
    format!("{game} – {:04}-{:02}-{:02} {:02}-{:02}-{:02}", t[0], t[1], t[2], t[3], t[4], t[5])
}

/// What a file name says about a clip.
#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub game: String,
    pub time: [u16; 6],
    /// Text after the time, such as `(trim)`.
    pub rest: String,
}

pub fn parse(stem: &str) -> Option<Parsed> {
    let (game, tail) = stem.rsplit_once(" – ")?;
    let time = tail.get(..19)?;
    let mut t = [0; 6];
    let mut parts = time.split(['-', ' ']);
    for (slot, len) in t.iter_mut().zip([4, 2, 2, 2, 2, 2]) {
        *slot = parts.next().filter(|p| p.len() == len)?.parse().ok()?;
    }
    let rest = tail[19..].trim();
    // Windows and Cliper add a number when a name is taken. That is not part of the title.
    let number = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')).is_some_and(|r| r.parse::<u32>().is_ok());
    Some(Parsed { game: game.into(), time: t, rest: if number { String::new() } else { rest.into() } })
}

/// A path in `folder` that `taken` does not claim, adding " (2)", " (3)" and so on if needed.
pub fn free_path(folder: &Path, stem: &str, ext: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let first = folder.join(format!("{stem}.{ext}"));
    if !taken(&first) {
        return first;
    }
    (2..).map(|n| folder.join(format!("{stem} ({n}).{ext}"))).find(|p| !taken(p)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: [u16; 6] = [2026, 1, 31, 21, 4, 33];

    #[test]
    fn names_can_be_read_back() {
        let name = clip_name("Counter-Strike 2", T);
        assert_eq!(name, "Counter-Strike 2 – 2026-01-31 21-04-33");
        assert_eq!(parse(&name), Some(Parsed { game: "Counter-Strike 2".into(), time: T, rest: "".into() }));
        assert_eq!(parse(&format!("{name} (2)")).unwrap().rest, "");
        assert_eq!(parse(&format!("{name} (trim)")).unwrap().rest, "(trim)");
        assert_eq!(parse("A – B – 2026-01-31 21-04-33").unwrap().game, "A – B");
    }

    #[test]
    fn other_names_are_left_alone() {
        for name in ["holiday", "Game – yesterday", "Game – 2026-1-31 21-04-33", "Game – 2026-01-31 21-04-3é", ""] {
            assert_eq!(parse(name), None, "{name}");
        }
    }

    #[test]
    fn taken_names_get_a_number() {
        let dir = Path::new("C:/Clips");
        let taken = [dir.join("a.mp4"), dir.join("a (2).mp4")];
        assert_eq!(free_path(dir, "a", "mp4", |p| taken.contains(&p.to_path_buf())), dir.join("a (3).mp4"));
        assert_eq!(free_path(dir, "b", "mp4", |_| false), dir.join("b.mp4"));
    }
}
