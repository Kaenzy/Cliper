//! The list of clips. The files on disk are the truth; this SQLite index makes them quick to show
//! and remembers favourites and uploads.

use crate::edit::Edit;
use crate::{games, names, shell};
use cliper_engine::mp4::{self, Info, Written};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: i64,
    pub path: PathBuf,
    /// What the user called it. Empty means "use the game's name".
    pub title: String,
    pub game: String,
    /// Milliseconds since 1970.
    pub made: i64,
    pub seconds: f64,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub tracks: Vec<String>,
    pub favourite: bool,
    /// What the user did in the editor and did not export yet.
    pub edit: Option<Edit>,
}

impl Clip {
    pub fn label(&self) -> &str {
        [&self.title, &self.game].into_iter().find(|s| !s.is_empty()).map_or("Clip", |s| s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub id: i64,
    pub title: String,
    /// `litterbox` or `youtube`.
    pub provider: String,
    /// The provider's own name for it, such as a YouTube video ID.
    pub remote: String,
    pub url: String,
    pub visibility: String,
    pub made: i64,
    pub expires: Option<i64>,
    /// It no longer exists at the provider.
    pub gone: bool,
    pub seconds: f64,
}

pub struct Library {
    db: Mutex<Connection>,
    pictures: PathBuf,
}

const TABLES: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS clips (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE COLLATE NOCASE,
    title TEXT NOT NULL,
    game TEXT NOT NULL,
    made INTEGER NOT NULL,
    seconds REAL NOT NULL,
    bytes INTEGER NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    fps REAL NOT NULL,
    tracks TEXT NOT NULL,
    favourite INTEGER NOT NULL DEFAULT 0,
    edit TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS uploads (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    provider TEXT NOT NULL,
    remote TEXT NOT NULL,
    url TEXT NOT NULL,
    visibility TEXT NOT NULL,
    made INTEGER NOT NULL,
    expires INTEGER,
    gone INTEGER NOT NULL DEFAULT 0,
    seconds REAL NOT NULL
);";

type Result<T> = rusqlite::Result<T>;

fn clip(r: &Row) -> Result<Clip> {
    let tracks: String = r.get("tracks")?;
    Ok(Clip {
        id: r.get("id")?,
        path: PathBuf::from(r.get::<_, String>("path")?),
        title: r.get("title")?,
        game: r.get("game")?,
        made: r.get("made")?,
        seconds: r.get("seconds")?,
        bytes: r.get::<_, i64>("bytes")? as u64,
        width: r.get("width")?,
        height: r.get("height")?,
        fps: r.get("fps")?,
        tracks: tracks.lines().map(String::from).collect(),
        favourite: r.get("favourite")?,
        edit: serde_json::from_str(&r.get::<_, String>("edit")?).ok(),
    })
}

fn upload(r: &Row) -> Result<Upload> {
    Ok(Upload {
        id: r.get("id")?,
        title: r.get("title")?,
        provider: r.get("provider")?,
        remote: r.get("remote")?,
        url: r.get("url")?,
        visibility: r.get("visibility")?,
        made: r.get("made")?,
        expires: r.get("expires")?,
        gone: r.get("gone")?,
        seconds: r.get("seconds")?,
    })
}

impl Library {
    /// Opens the index. A damaged one is put aside and built again from the files.
    pub fn open(file: &Path, pictures: &Path) -> Result<Library> {
        let connect = || -> Result<Connection> {
            let db = Connection::open(file)?;
            db.execute_batch(TABLES)?;
            db.query_row("SELECT count(*) FROM clips", [], |_| Ok(()))?;
            Ok(db)
        };
        let is_new = !file.exists();
        let db = connect().or_else(|_| {
            let _ = std::fs::rename(file, file.with_extension("damaged"));
            let _ = std::fs::remove_dir_all(pictures);
            connect()
        })?;
        if is_new {
            // Numbers start again at 1, so old pictures would belong to the wrong clips.
            let _ = std::fs::remove_dir_all(pictures);
        }
        let _ = std::fs::create_dir_all(pictures);
        // The first change after opening waits until the disk has really stored it. That should
        // happen now, and not when the first clip of a game is saved.
        let _ = db.execute_batch("PRAGMA user_version = 0");
        Ok(Library { db: Mutex::new(db), pictures: pictures.into() })
    }

    pub fn clips(&self) -> Result<Vec<Clip>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached("SELECT * FROM clips ORDER BY made DESC, id DESC")?;
        let rows = q.query_map([], clip)?;
        rows.collect()
    }

    pub fn clip(&self, id: i64) -> Result<Option<Clip>> {
        self.db.lock().unwrap().query_row("SELECT * FROM clips WHERE id = ?1", [id], clip).optional()
    }

    /// Adds a file, or refreshes what is known about it. `None` if it is not a playable MP4.
    pub fn add(&self, path: &Path, modified: i64) -> Option<Clip> {
        let info = mp4::probe(path).ok()?;
        self.insert(path, modified, &info, path.metadata().ok()?.len())
    }

    /// Adds a clip that was written a moment ago. Everything about it is known, so nobody has to
    /// open the file again in the middle of a game.
    pub fn add_new(&self, w: &Written) -> Option<Clip> {
        self.insert(&w.path, shell::unix_ms(), &w.info, w.bytes)
    }

    fn insert(&self, path: &Path, modified: i64, info: &Info, bytes: u64) -> Option<Clip> {
        let stem = path.file_stem()?.to_string_lossy().to_string();
        let (title, game, made) = match names::parse(&stem) {
            Some(p) if p.rest.is_empty() => (String::new(), p.game, shell::to_unix_ms(p.time).unwrap_or(modified)),
            Some(p) => (format!("{} {}", p.game, p.rest), p.game, shell::to_unix_ms(p.time).unwrap_or(modified)),
            None => (stem, String::new(), modified),
        };
        let db = self.db.lock().unwrap();
        db.query_row(
            "INSERT INTO clips (path, title, game, made, seconds, bytes, width, height, fps, tracks)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (path) DO UPDATE SET seconds = excluded.seconds, bytes = excluded.bytes, width = excluded.width,
                height = excluded.height, fps = excluded.fps, tracks = excluded.tracks
             RETURNING *",
            params![path.to_string_lossy(), title, game, made, info.seconds, bytes as i64, info.width, info.height, info.fps, info.audio.join("\n")],
            clip,
        )
        .ok()
    }

    /// Brings the index in line with the folder. Returns whether anything changed.
    pub fn scan(&self, folder: &Path) -> io::Result<bool> {
        let key = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut files = HashMap::new();
        for e in std::fs::read_dir(folder)?.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")) {
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
                files.insert(key(&path), (path, meta.len(), modified));
            }
        }
        let (mut missing, mut changed) = (Vec::new(), false);
        for c in self.clips().map_err(io::Error::other)? {
            match files.remove(&key(&c.path)) {
                Some((_, bytes, _)) if bytes == c.bytes => {}
                Some((path, _, modified)) => {
                    self.add(&path, modified);
                    self.forget_pictures(c.id);
                    changed = true;
                }
                // Clips from an earlier folder stay, and so do those on a drive that is unplugged.
                None if !c.path.exists() && c.path.parent().is_some_and(Path::exists) => missing.push(c),
                None => {}
            }
        }
        let mut new: Vec<_> = files.into_values().collect();
        new.sort_by_key(|f| f.2);
        for (path, bytes, modified) in new {
            // A file renamed in Explorer keeps its game, its star and its pictures.
            let twin = missing.iter().position(|c: &Clip| c.bytes == bytes && mp4::probe(&path).is_ok_and(|i| i.seconds == c.seconds));
            if let Some(i) = twin {
                let old = missing.swap_remove(i);
                let title = path.file_stem().unwrap_or_default().to_string_lossy();
                let title = if names::parse(&title).is_some() { "".into() } else { title };
                let _ = self.db.lock().unwrap().execute("UPDATE clips SET path = ?1, title = ?2 WHERE id = ?3", params![path.to_string_lossy(), title, old.id]);
                changed = true;
            } else {
                changed |= self.add(&path, modified).is_some();
            }
        }
        changed |= !missing.is_empty();
        self.forget(&missing.iter().map(|c| c.id).collect::<Vec<_>>());
        Ok(changed)
    }

    /// Gives the file a new name. An empty title brings back the game's name.
    pub fn rename(&self, id: i64, title: &str) -> io::Result<()> {
        let c = self.clip(id).map_err(io::Error::other)?.ok_or(io::ErrorKind::NotFound)?;
        let title = if title.trim().is_empty() { String::new() } else { games::tidy(title) };
        if title == c.title {
            return Ok(());
        }
        let stem = if title.is_empty() { names::clip_name(if c.game.is_empty() { "Clip" } else { &c.game }, shell::from_unix_ms(c.made)) } else { title.clone() };
        let folder = c.path.parent().unwrap_or(Path::new(""));
        let same = |p: &Path| p.to_string_lossy().to_lowercase() == c.path.to_string_lossy().to_lowercase();
        let path = names::free_path(folder, &stem, "mp4", |p| p.exists() && !same(p));
        std::fs::rename(&c.path, &path)?;
        self.db
            .lock()
            .unwrap()
            .execute("UPDATE clips SET path = ?1, title = ?2 WHERE id = ?3", params![path.to_string_lossy(), title, id])
            .map_err(io::Error::other)?;
        Ok(())
    }

    pub fn set_favourite(&self, ids: &[i64], on: bool) -> Result<()> {
        let db = self.db.lock().unwrap();
        for id in ids {
            db.execute("UPDATE clips SET favourite = ?1 WHERE id = ?2", params![on, id])?;
        }
        Ok(())
    }

    pub fn set_edit(&self, id: i64, edit: Option<&Edit>) -> Result<()> {
        let text = edit.and_then(|e| serde_json::to_string(e).ok()).unwrap_or_default();
        self.db.lock().unwrap().execute("UPDATE clips SET edit = ?1 WHERE id = ?2", params![text, id]).map(|_| ())
    }

    /// A clip made from another one belongs to the same game and moment.
    pub fn inherit(&self, id: i64, from: &Clip) -> Result<()> {
        self.db.lock().unwrap().execute("UPDATE clips SET game = ?1, made = ?2 WHERE id = ?3", params![from.game, from.made, id]).map(|_| ())
    }

    /// Removes clips from the index. Their files are not touched.
    pub fn forget(&self, ids: &[i64]) {
        for id in ids {
            let _ = self.db.lock().unwrap().execute("DELETE FROM clips WHERE id = ?1", [id]);
            self.forget_pictures(*id);
        }
    }

    pub fn picture(&self, id: i64, kind: &str) -> PathBuf {
        self.pictures.join(format!("{id}-{kind}"))
    }

    fn forget_pictures(&self, id: i64) {
        for kind in ["thumb.jpg", "strip.jpg", "film.jpg", "wave-0.png", "wave-1.png", "wave-2.png", "wave-3.png"] {
            let _ = std::fs::remove_file(self.picture(id, kind));
        }
    }

    pub fn uploads(&self) -> Result<Vec<Upload>> {
        let db = self.db.lock().unwrap();
        let mut q = db.prepare_cached("SELECT * FROM uploads ORDER BY made DESC, id DESC")?;
        let rows = q.query_map([], upload)?;
        rows.collect()
    }

    pub fn upload(&self, id: i64) -> Result<Option<Upload>> {
        self.db.lock().unwrap().query_row("SELECT * FROM uploads WHERE id = ?1", [id], upload).optional()
    }

    /// Remembers an upload and keeps a copy of the clip's picture for it.
    pub fn add_upload(&self, u: &Upload, clip: i64) -> Result<Upload> {
        let new = self.db.lock().unwrap().query_row(
            "INSERT INTO uploads (title, provider, remote, url, visibility, made, expires, seconds)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING *",
            params![u.title, u.provider, u.remote, u.url, u.visibility, u.made, u.expires, u.seconds],
            upload,
        )?;
        let _ = std::fs::copy(self.picture(clip, "thumb.jpg"), self.picture(new.id, "upload.jpg"));
        Ok(new)
    }

    pub fn set_visibility(&self, id: i64, visibility: &str) -> Result<()> {
        self.db.lock().unwrap().execute("UPDATE uploads SET visibility = ?1 WHERE id = ?2", params![visibility, id]).map(|_| ())
    }

    pub fn set_gone(&self, id: i64) -> Result<()> {
        self.db.lock().unwrap().execute("UPDATE uploads SET gone = 1 WHERE id = ?1", [id]).map(|_| ())
    }

    pub fn forget_upload(&self, id: i64) -> Result<()> {
        let _ = std::fs::remove_file(self.picture(id, "upload.jpg"));
        self.db.lock().unwrap().execute("DELETE FROM uploads WHERE id = ?1", [id]).map(|_| ())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An empty library in its own folder.
    pub fn sandbox(name: &str) -> (Library, PathBuf) {
        let dir = std::env::temp_dir().join("cliper-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let clips = dir.join("clips");
        std::fs::create_dir_all(&clips).unwrap();
        (Library::open(&dir.join("index.db"), &dir.join("pictures")).unwrap(), clips)
    }

    const SAMPLE: &[u8] = include_bytes!("../tests/sample.mp4");

    #[test]
    fn the_index_can_be_rebuilt_from_the_files() {
        let (lib, clips) = sandbox("rebuild");
        std::fs::write(clips.join("Rust – 2026-01-31 21-04-33.mp4"), SAMPLE).unwrap();
        std::fs::write(clips.join("best shot.mp4"), SAMPLE).unwrap();
        std::fs::write(clips.join("broken.mp4"), b"not a video").unwrap();
        std::fs::write(clips.join("half.mp4.part"), SAMPLE).unwrap();
        assert!(lib.scan(&clips).unwrap());
        assert!(!lib.scan(&clips).unwrap(), "a second look finds nothing new");
        let before = lib.clips().unwrap();
        assert_eq!(before.len(), 2);
        let rust = before.iter().find(|c| c.game == "Rust").unwrap();
        assert_eq!((rust.label(), rust.made), ("Rust", shell::to_unix_ms([2026, 1, 31, 21, 4, 33]).unwrap()));
        assert!(rust.seconds > 0.5 && rust.width == 320 && rust.bytes == SAMPLE.len() as u64);
        assert!(before.iter().any(|c| c.title == "best shot"));

        // The same files give the same list after the index is lost or damaged.
        drop(lib);
        let db = clips.with_file_name("index.db");
        for ext in ["db", "db-wal", "db-shm"] {
            let _ = std::fs::remove_file(db.with_extension(ext));
        }
        std::fs::write(&db, b"this is not a database, but it is long enough to look like one".repeat(40)).unwrap();
        let lib = Library::open(&db, &clips.with_file_name("pictures")).unwrap();
        lib.scan(&clips).unwrap();
        let strip = |c: Vec<Clip>| {
            let mut v: Vec<_> = c.into_iter().map(|c| (c.path, c.title, c.game, c.made, c.bytes)).collect();
            v.sort();
            v
        };
        assert_eq!(strip(lib.clips().unwrap()), strip(before));
    }

    #[test]
    fn a_new_clip_is_added_without_opening_its_file() {
        let (lib, clips) = sandbox("new");
        let path = clips.join("Rust – 2026-01-31 21-04-33.mp4");
        std::fs::write(&path, SAMPLE).unwrap();
        let read = lib.add(&path, 0).unwrap();
        let w = Written { seconds: read.seconds, bytes: read.bytes, info: mp4::probe(&path).unwrap(), path };
        std::fs::remove_file(&w.path).unwrap();
        lib.forget(&[read.id]);
        let new = lib.add_new(&w).unwrap();
        assert_eq!(Clip { id: read.id, ..new }, read);
    }

    #[test]
    fn renaming_keeps_the_star() {
        let (lib, clips) = sandbox("rename");
        std::fs::write(clips.join("Rust – 2026-01-31 21-04-33.mp4"), SAMPLE).unwrap();
        lib.scan(&clips).unwrap();
        let id = lib.clips().unwrap()[0].id;
        lib.set_favourite(&[id], true).unwrap();

        // In Cliper
        lib.rename(id, "Roof: camp?").unwrap();
        let c = lib.clip(id).unwrap().unwrap();
        assert_eq!((c.title.as_str(), c.game.as_str()), ("Roof- camp", "Rust"));
        assert!(clips.join("Roof- camp.mp4").exists());

        // In Explorer
        std::fs::rename(&c.path, clips.join("Sniper.mp4")).unwrap();
        assert!(lib.scan(&clips).unwrap());
        let c = lib.clip(id).unwrap().unwrap();
        assert_eq!((c.title.as_str(), c.game.as_str(), c.favourite), ("Sniper", "Rust", true));

        // Back to the original name
        lib.rename(id, " ").unwrap();
        assert!(clips.join("Rust – 2026-01-31 21-04-33.mp4").exists());
    }

    #[test]
    fn deleted_files_leave_the_list_but_an_unplugged_drive_does_not_empty_it() {
        let (lib, clips) = sandbox("missing");
        let other = clips.with_file_name("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(clips.join("a.mp4"), SAMPLE).unwrap();
        std::fs::write(other.join("b.mp4"), SAMPLE).unwrap();
        lib.scan(&clips).unwrap();
        lib.scan(&other).unwrap();
        assert_eq!(lib.clips().unwrap().len(), 2);
        std::fs::remove_file(clips.join("a.mp4")).unwrap();
        lib.scan(&clips).unwrap();
        assert_eq!(lib.clips().unwrap().len(), 1);
        std::fs::remove_dir_all(&other).unwrap();
        lib.scan(&clips).unwrap();
        assert_eq!(lib.clips().unwrap().len(), 1, "its folder is gone, so the drive may be unplugged");
    }
}
