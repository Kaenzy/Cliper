//! Uploads. Nothing leaves this PC until the user presses Share.

use crate::jobs::Ticket;
use crate::net::{self, Meter};
use crate::shell;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

pub struct Item<'a> {
    pub file: &'a Path,
    pub title: &'a str,
    /// For providers with a choice: `unlisted`, `private` or `public`.
    pub visibility: &'a str,
    /// For providers whose links expire.
    pub hours: u32,
}

pub struct Link {
    pub remote: String,
    pub url: String,
    pub visibility: String,
    pub expires: Option<i64>,
}

pub trait UploadProvider {
    fn upload(&self, item: &Item, t: &Ticket) -> Result<Link, String>;
}

/// Free, no account. Links disappear by themselves and cannot be deleted earlier.
pub struct Litterbox {
    pub api: String,
}

impl Default for Litterbox {
    fn default() -> Self {
        Litterbox { api: "https://litterbox.catbox.moe/resources/internals/api.php".into() }
    }
}

const LARGEST: u64 = 1_000_000_000;

impl UploadProvider for Litterbox {
    fn upload(&self, item: &Item, t: &Ticket) -> Result<Link, String> {
        let file = File::open(item.file).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        if size > LARGEST {
            return Err("Litterbox takes files up to 1 GB. Trim the clip, or export it smaller first.".into());
        }
        // The real name would tell strangers the game and the time.
        let name = format!("{}.{}", net::random(12), item.file.extension().unwrap_or_default().to_string_lossy());
        let b = format!("cliper-{}", net::random(24));
        let field = |name: &str, value: &str| format!("--{b}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n");
        let head = field("reqtype", "fileupload")
            + &field("time", &format!("{}h", item.hours))
            + &format!("--{b}\r\nContent-Disposition: form-data; name=\"fileToUpload\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n");
        let tail = format!("\r\n--{b}--\r\n");
        let total = head.len() as u64 + size + tail.len() as u64;
        t.step("Uploading");
        let mut body = Meter { inner: Cursor::new(head).chain(file).chain(Cursor::new(tail)), sent: 0, total, ticket: t };
        let mut answer = net::agent()
            .post(&self.api)
            .header("content-type", &format!("multipart/form-data; boundary={b}"))
            .header("content-length", total)
            .send(ureq::SendBody::from_reader(&mut body))
            .map_err(net::explain)?;
        let status = answer.status().as_u16();
        let text = answer.body_mut().read_to_string().unwrap_or_default();
        let text = text.trim();
        let is_link = text.starts_with("https://") && text.len() < 200 && !text.contains(|c: char| c.is_whitespace() || c.is_control() || "<>\"".contains(c));
        match status {
            200 if is_link => Ok(Link {
                remote: text.rsplit('/').next().unwrap_or_default().into(),
                url: text.into(),
                visibility: "unlisted".into(),
                expires: Some(shell::unix_ms() + item.hours as i64 * 3_600_000),
            }),
            413 => Err("The file is too big for Litterbox.".into()),
            429 => Err("Litterbox wants a break. Try again in a few minutes.".into()),
            _ => Err(format!("Litterbox did not accept the file (code {status}). It may be down, so try again later.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::fake;

    fn item(file: &Path) -> Item<'_> {
        Item { file, title: "Secret Game – 2026", visibility: "", hours: 24 }
    }

    #[test]
    fn litterbox_gets_the_file_and_nothing_personal() {
        let dir = std::env::temp_dir().join("cliper-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Secret Game – 2026-01-31 21-04-33.mp4");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&file, &data).unwrap();
        let server = fake::serve(|_, _, _| (200, vec![], "https://litter.catbox.moe/abc123.mp4\n".into()));
        let link = Litterbox { api: server.url.clone() }.upload(&item(&file), &Ticket::for_test()).unwrap();
        assert_eq!((link.url.as_str(), link.remote.as_str()), ("https://litter.catbox.moe/abc123.mp4", "abc123.mp4"));
        assert!((link.expires.unwrap() - shell::unix_ms() - 24 * 3_600_000).abs() < 5000);

        let log = server.log.lock().unwrap();
        let q = &log[0];
        assert_eq!(q.header("transfer-encoding"), "", "the size is known, so it must be sent");
        assert_eq!(q.header("content-length").parse::<usize>().unwrap(), q.body.len());
        assert!(q.body.windows(data.len()).any(|w| w == data), "the file must arrive unchanged");
        let text = String::from_utf8_lossy(&q.body);
        assert!(text.contains("name=\"time\"\r\n\r\n24h\r\n") && text.contains("name=\"reqtype\"\r\n\r\nfileupload\r\n"));
        assert!(!text.contains("Secret") && !text.contains("2026-01-31"));
    }

    #[test]
    fn strange_answers_are_not_shown_as_links() {
        let file = std::env::temp_dir().join("cliper-tests").join("strange.mp4");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        for (status, body) in [(200, "<html>Maintenance</html>"), (200, "http://evil.example/a.mp4"), (500, "https://ok.example/a"), (200, "")] {
            let server = fake::serve(move |_, _, _| (status, vec![], body.into()));
            assert!(Litterbox { api: server.url.clone() }.upload(&item(&file), &Ticket::for_test()).is_err(), "{status} {body}");
        }
    }
}
