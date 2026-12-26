//! The optional YouTube connection: sign-in, uploads, and managing what Cliper uploaded.
//!
//! Google's permission covers the whole channel, so this module limits itself: everything that
//! changes or deletes a video takes the number of an upload in our own list, never a video ID.

use crate::jobs::Ticket;
use crate::library::{Library, Upload};
use crate::net::{self, escape, Meter};
use crate::share::{Item, Link, UploadProvider};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ureq::http::Response;
use ureq::Body;
use windows::core::HSTRING;

const SCOPE: &str = "https://www.googleapis.com/auth/youtube.force-ssl";
const CLIENT_ID: Option<&str> = option_env!("GOOGLE_CLIENT_ID");
/// Google does not treat the secret of a desktop app as confidential.
const CLIENT_SECRET: Option<&str> = option_env!("GOOGLE_CLIENT_SECRET");

pub const RECONNECT: &str = "YouTube access has ended. Please reconnect in Settings.";
/// The dashboard turns a link at the end into a button.
const NO_CHANNEL: &str = "This Google account has no YouTube channel yet. Create one (it's free), then connect again. https://www.youtube.com/create_channel";
const GONE: &str = "This video no longer exists on YouTube.";

/// Kept in the Windows Credential Manager.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub refresh_token: String,
    pub channel: String,
}

pub trait Vault: Send + Sync {
    fn load(&self) -> Option<Login>;
    fn save(&self, login: Option<&Login>) -> Result<(), String>;
}

/// What the dashboard may know. Tokens never go there.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Account {
    /// False in a build without a Google client.
    pub available: bool,
    pub channel: Option<String>,
    pub expired: bool,
}

pub struct YouTube {
    pub api: String,
    pub tokens: String,
    vault: Box<dyn Vault>,
    library: Arc<Library>,
    access: Mutex<Option<(String, Instant)>>,
    expired: AtomicBool,
    stop_waiting: AtomicBool,
}

type Answer = Result<(u16, Value), String>;

fn read(mut r: Response<Body>) -> (u16, Value) {
    let v = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    (r.status().as_u16(), v)
}

/// Puts Google's error codes into plain words.
fn refusal(status: u16, v: &Value) -> String {
    let reason = v["error"]["errors"][0]["reason"].as_str().unwrap_or_default();
    let message = v["error"]["message"].as_str().unwrap_or("unknown reason");
    match (status, reason) {
        (_, "quotaExceeded" | "rateLimitExceeded" | "userRateLimitExceeded" | "dailyLimitExceeded") => "YouTube's limit for today is used up. Try again tomorrow.".into(),
        (_, "uploadLimitExceeded") => "This channel cannot upload more videos today. Try again tomorrow.".into(),
        (_, "youtubeSignupRequired") => NO_CHANNEL.into(),
        // Google's text says which project it is and links to the page with the switch.
        (_, "accessNotConfigured") => {
            let page = message.split_whitespace().find(|w| w.starts_with("https://console.")).unwrap_or("https://console.cloud.google.com/apis/library/youtube.googleapis.com");
            format!("YouTube isn't switched on in Cliper's Google project. Click Enable on the page below, wait two minutes and connect again. {page}")
        }
        (404, _) | (_, "videoNotFound") => GONE.into(),
        (401, _) => RECONNECT.into(),
        _ => format!("YouTube said no: {message}"),
    }
}

impl YouTube {
    pub fn new(library: Arc<Library>, vault: Box<dyn Vault>) -> YouTube {
        YouTube {
            api: "https://www.googleapis.com".into(),
            tokens: "https://oauth2.googleapis.com".into(),
            vault,
            library,
            access: Mutex::new(None),
            expired: AtomicBool::new(false),
            stop_waiting: AtomicBool::new(false),
        }
    }

    pub fn account(&self) -> Account {
        let channel = self.vault.load().map(|l| l.channel);
        Account { available: CLIENT_ID.is_some_and(|c| !c.is_empty()), expired: channel.is_some() && self.expired.load(Relaxed), channel }
    }

    /// Asks Google for tokens. `None` means that the user has to sign in again.
    fn token(&self, fields: &[(&str, &str)]) -> Result<Option<Value>, String> {
        let mut form = vec![("client_id", CLIENT_ID.unwrap_or_default()), ("client_secret", CLIENT_SECRET.unwrap_or_default())];
        form.extend_from_slice(fields);
        let body: Vec<String> = form.iter().map(|(k, v)| format!("{k}={}", escape(v))).collect();
        let r = net::agent().post(format!("{}/token", self.tokens)).header("content-type", "application/x-www-form-urlencoded").send(body.join("&"));
        match read(r.map_err(net::explain)?) {
            (200, v) => Ok(Some(v)),
            (400 | 401, v) if v["error"] == "invalid_grant" => Ok(None),
            (s, v) => Err(format!("Google sign-in failed: {}", v["error_description"].as_str().unwrap_or(&s.to_string()))),
        }
    }

    fn remember(&self, v: &Value) -> Result<String, String> {
        let token = v["access_token"].as_str().ok_or("Google sent no access token")?.to_string();
        let life = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(120);
        *self.access.lock().unwrap() = Some((token.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(token)
    }

    /// A valid access token, renewed when needed.
    fn access(&self) -> Result<String, String> {
        if let Some((t, until)) = &*self.access.lock().unwrap() {
            if Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let login = self.vault.load().ok_or("YouTube is not connected.")?;
        match self.token(&[("grant_type", "refresh_token"), ("refresh_token", &login.refresh_token)])? {
            Some(v) => {
                self.expired.store(false, Relaxed);
                self.remember(&v)
            }
            None => {
                self.expired.store(true, Relaxed);
                Err(RECONNECT.into())
            }
        }
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Answer {
        for round in 0.. {
            let auth = format!("Bearer {}", self.access()?);
            let url = format!("{}/youtube/v3/{path}", self.api);
            let a = net::agent();
            let r = match (method, body) {
                ("PUT", Some(b)) => a.put(&url).header("authorization", &auth).header("content-type", "application/json").send(b.to_string()),
                ("DELETE", _) => a.delete(&url).header("authorization", &auth).call(),
                _ => a.get(&url).header("authorization", &auth).call(),
            };
            let answer = read(r.map_err(net::explain)?);
            // While signing in there is nothing to renew yet.
            if answer.0 == 401 && round == 0 && self.vault.load().is_some() {
                *self.access.lock().unwrap() = None;
                continue;
            }
            return Ok(answer);
        }
        unreachable!()
    }

    /// Lets the user sign in with their normal browser. Returns the channel's name.
    pub fn connect(&self, open: impl FnOnce(&str)) -> Result<String, String> {
        let id = CLIENT_ID.filter(|c| !c.is_empty()).ok_or("This build has no Google client.")?;
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let back = format!("http://127.0.0.1:{}", listener.local_addr().map_err(|e| e.to_string())?.port());
        let (verifier, state) = (net::random(64), net::random(24));
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
        open(&format!(
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&access_type=offline&prompt=select_account%20consent",
            escape(id),
            escape(&back),
            escape(SCOPE),
        ));
        self.stop_waiting.store(false, Relaxed);
        let (tab, code) = self.wait_for_code(&listener, &state)?;
        // The browser waits for the real result, so it never says "Connected" too early.
        let result = code.and_then(|c| self.finish(&c, &verifier, &back));
        match &result {
            Ok(channel) => show_page(tab, "Connected", &format!("Cliper can now upload to {channel}. You can close this tab.")),
            Err(e) => show_page(tab, "Not connected", &format!("{e} Close this tab and go back to Cliper.")),
        }
        result
    }

    pub fn cancel_connect(&self) {
        self.stop_waiting.store(true, Relaxed);
    }

    /// Waits for the browser to come back from Google.
    fn wait_for_code(&self, listener: &TcpListener, state: &str) -> Result<(TcpStream, Result<String, String>), String> {
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let until = Instant::now() + Duration::from_secs(300);
        while Instant::now() < until {
            if self.stop_waiting.load(Relaxed) {
                return Err(crate::media::CANCELLED.into());
            }
            let Ok((s, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            let _ = BufReader::new((&s).take(8192)).read_line(&mut line);
            match parse_return(&line, state) {
                Some(r) => return Ok((s, r)),
                None => show_page(s, "Cliper", ""),
            }
        }
        Err("Nobody signed in, so Cliper stopped waiting.".into())
    }

    fn finish(&self, code: &str, verifier: &str, back: &str) -> Result<String, String> {
        let fields = [("grant_type", "authorization_code"), ("code", code), ("code_verifier", verifier), ("redirect_uri", back)];
        let v = self.token(&fields)?.ok_or("Google did not accept the sign-in. Please try again.")?;
        // Google lets people untick single permissions.
        if !v["scope"].as_str().unwrap_or_default().split(' ').any(|s| s == SCOPE) {
            return Err("Cliper needs the YouTube permission. Please connect again and tick its box.".into());
        }
        let refresh = v["refresh_token"].as_str().ok_or("Google sent no permanent access. Please try again.")?;
        self.remember(&v)?;
        let (status, c) = self.call("GET", "channels?part=snippet&mine=true", None)?;
        if status != 200 {
            return Err(refusal(status, &c));
        }
        let channel = c["items"][0]["snippet"]["title"].as_str().ok_or(NO_CHANNEL)?;
        self.vault.save(Some(&Login { refresh_token: refresh.into(), channel: channel.into() }))?;
        self.expired.store(false, Relaxed);
        Ok(channel.into())
    }

    /// Takes the permission back at Google and forgets it here.
    pub fn disconnect(&self) -> Result<(), String> {
        if let Some(l) = self.vault.load() {
            // Even without internet the tokens must disappear from this PC.
            let _ = net::agent().post(format!("{}/revoke", self.tokens)).header("content-type", "application/x-www-form-urlencoded").send(format!("token={}", escape(&l.refresh_token)));
        }
        *self.access.lock().unwrap() = None;
        self.expired.store(false, Relaxed);
        self.vault.save(None)
    }

    /// Only uploads from our own list can be changed.
    fn own(&self, upload: i64) -> Result<Upload, String> {
        let u = self.library.upload(upload).map_err(|e| e.to_string())?.ok_or("Cliper does not know this upload.")?;
        if u.provider != "youtube" || u.remote.is_empty() {
            return Err("This is not a YouTube video from Cliper.".into());
        }
        if u.gone { Err(GONE.into()) } else { Ok(u) }
    }

    fn mark_gone(&self, u: &Upload) {
        let _ = self.library.set_gone(u.id);
    }

    pub fn set_visibility(&self, upload: i64, visibility: &str) -> Result<String, String> {
        let u = self.own(upload)?;
        if !["unlisted", "private", "public"].contains(&visibility) {
            return Err("Unknown visibility".into());
        }
        let path = format!("videos?part=status&id={}", escape(&u.remote));
        let (s, v) = self.call("GET", &path, None)?;
        if s != 200 {
            return Err(refusal(s, &v));
        }
        let Some(old) = v["items"][0]["status"].as_object() else {
            self.mark_gone(&u);
            return Err(GONE.into());
        };
        // YouTube resets every setting that is left out, so the current ones go back with it.
        let mut status = serde_json::Map::new();
        for key in ["embeddable", "license", "publicStatsViewable", "selfDeclaredMadeForKids", "containsSyntheticMedia"] {
            if let Some(x) = old.get(key) {
                status.insert(key.into(), x.clone());
            }
        }
        status.insert("privacyStatus".into(), visibility.into());
        let (s, v) = self.call("PUT", "videos?part=status", Some(&json!({ "id": u.remote, "status": status })))?;
        if s != 200 {
            return Err(refusal(s, &v));
        }
        let real = v["status"]["privacyStatus"].as_str().unwrap_or(visibility).to_string();
        self.library.set_visibility(u.id, &real).map_err(|e| e.to_string())?;
        Ok(real)
    }

    /// Deletes the video from YouTube for good. The file on this PC stays.
    pub fn delete(&self, upload: i64) -> Result<(), String> {
        let u = self.own(upload)?;
        let (s, v) = self.call("DELETE", &format!("videos?id={}", escape(&u.remote)), None)?;
        match s {
            200 | 204 | 404 => {
                self.mark_gone(&u);
                Ok(())
            }
            _ => Err(refusal(s, &v)),
        }
    }

    fn begin(&self, item: &Item, size: u64) -> Result<String, String> {
        let title: String = item.title.chars().filter(|c| !"<>".contains(*c)).take(100).collect();
        let info = json!({
            "snippet": { "title": title, "categoryId": "20" },
            "status": { "privacyStatus": item.visibility, "selfDeclaredMadeForKids": false },
        });
        let url = format!("{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status&notifySubscribers=false", self.api);
        for round in 0.. {
            let r = net::agent()
                .post(&url)
                .header("authorization", format!("Bearer {}", self.access()?))
                .header("content-type", "application/json; charset=UTF-8")
                .header("x-upload-content-type", "video/*")
                .header("x-upload-content-length", size)
                .send(info.to_string())
                .map_err(net::explain)?;
            if r.status() == 200 {
                let place = r.headers().get("location").and_then(|v| v.to_str().ok()).map(String::from);
                return place.ok_or("YouTube gave no place to upload to.".into());
            }
            let (s, v) = read(r);
            if s == 401 && round == 0 {
                *self.access.lock().unwrap() = None;
                continue;
            }
            return Err(refusal(s, &v));
        }
        unreachable!()
    }
}

/// Answers the browser with a small page.
fn show_page(mut tab: TcpStream, title: &str, text: &str) {
    let safe = text.replace('&', "&amp;").replace('<', "&lt;");
    let page = format!("<!doctype html><meta charset=utf-8><title>{title}</title><style>body{{font:16px system-ui;background:#0e0f11;color:#f1f2f3;display:grid;place-content:center;height:90vh;text-align:center}}p{{max-width:520px;color:#a6abb0;overflow-wrap:anywhere}}</style><h1>{title}</h1><p>{safe}</p>");
    let _ = write!(tab, "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}", page.len());
}

/// What the browser brings back: the code, a refusal, or nothing useful such as a favicon request.
fn parse_return(line: &str, state: &str) -> Option<Result<String, String>> {
    let query = line.strip_prefix("GET /?")?.split(' ').next()?;
    let get = |key: &str| query.split('&').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).map(unescape);
    if get("state").as_deref() != Some(state) {
        return None; // not from our own request
    }
    match (get("code"), get("error")) {
        (Some(c), _) => Some(Ok(c)),
        (_, Some(e)) if e == "access_denied" => Some(Err("The permission was not given.".into())),
        (_, Some(e)) => Some(Err(format!("Google sign-in failed: {e}"))),
        _ => None,
    }
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into()
}

impl UploadProvider for YouTube {
    fn upload(&self, item: &Item, t: &Ticket) -> Result<Link, String> {
        let mut file = File::open(item.file).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        // YouTube makes videos public if this is missing or wrong.
        if !["unlisted", "private", "public"].contains(&item.visibility) {
            return Err("Unknown visibility".into());
        }
        t.step("Uploading");
        let place = self.begin(item, size)?;
        let (mut offset, mut failures) = (0u64, 0u32);
        let video = loop {
            t.check()?;
            file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            let mut body = Meter { inner: (&file).take(size - offset), sent: offset, total: size, ticket: t };
            let sent = net::agent()
                .put(&place)
                .header("content-length", size - offset)
                .header("content-range", format!("bytes {offset}-{}/{size}", size.saturating_sub(1)))
                .send(ureq::SendBody::from_reader(&mut body));
            match sent.map(read) {
                Ok((200 | 201, v)) => break v,
                Ok((s @ (400 | 401 | 403), v)) => return Err(refusal(s, &v)),
                Ok((404 | 410, _)) => return Err("YouTube forgot this upload. Please try again.".into()),
                Ok(_) | Err(_) => {}
            }
            // The connection broke. Ask how much arrived and carry on from there.
            t.check()?;
            failures += 1;
            if failures > 8 {
                return Err("The connection keeps breaking. Try again later.".into());
            }
            t.wait(Duration::from_millis(self.pause(failures)))?;
            let asked = net::agent().put(&place).header("content-range", format!("bytes */{size}")).header("content-length", 0).send_empty();
            match asked {
                Ok(r) if r.status() == 308 => {
                    let got = r.headers().get("range").and_then(|v| v.to_str().ok()?.rsplit('-').next()?.parse::<u64>().ok()).map_or(0, |n| n + 1);
                    if got > offset {
                        failures = 0;
                    }
                    offset = got.min(size);
                }
                Ok(r) if r.status() == 200 || r.status() == 201 => break read(r).1,
                _ => {}
            }
        };
        let id = video["id"].as_str().ok_or("YouTube did not name the video.")?.to_string();
        // Show what YouTube really did, not what was asked for.
        let mut visibility = video["status"]["privacyStatus"].as_str().unwrap_or(item.visibility).to_string();
        if let Ok((200, v)) = self.call("GET", &format!("videos?part=status&id={}", escape(&id)), None) {
            if let Some(real) = v["items"][0]["status"]["privacyStatus"].as_str() {
                visibility = real.into();
            }
        }
        Ok(Link { url: format!("https://youtu.be/{id}"), remote: id, visibility, expires: None })
    }
}

impl YouTube {
    fn pause(&self, failures: u32) -> u64 {
        // Tests talk to this PC and need no patience.
        if self.api.starts_with("http://127.0.0.1") { 1 } else { 1000 << failures.min(6) }
    }
}

/// An entry in the Windows Credential Manager, where browsers and Git keep their logins too.
pub struct WindowsVault(pub &'static str);

impl Vault for WindowsVault {
    fn load(&self) -> Option<Login> {
        use windows::Win32::Security::Credentials::*;
        unsafe {
            let mut c = std::ptr::null_mut();
            CredReadW(&HSTRING::from(self.0), CRED_TYPE_GENERIC, None, &mut c).ok()?;
            let blob = std::slice::from_raw_parts((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
            let login = serde_json::from_slice(blob).ok();
            CredFree(c.cast());
            login
        }
    }

    fn save(&self, login: Option<&Login>) -> Result<(), String> {
        use windows::Win32::Security::Credentials::*;
        unsafe {
            let Some(l) = login else {
                let _ = CredDeleteW(&HSTRING::from(self.0), CRED_TYPE_GENERIC, None);
                return Ok(());
            };
            let mut blob = serde_json::to_vec(l).map_err(|e| e.to_string())?;
            let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let (mut entry, mut user) = (wide(self.0), wide("YouTube"));
            let c = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: windows::core::PWSTR(entry.as_mut_ptr()),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                UserName: windows::core::PWSTR(user.as_mut_ptr()),
                ..Default::default()
            };
            CredWriteW(&c, 0).map_err(|e| format!("Windows could not store the sign-in: {}", e.message()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::sandbox;
    use crate::net::fake::{self, Reply, Request};

    struct Pocket(Mutex<Option<Login>>);

    impl Vault for Pocket {
        fn load(&self) -> Option<Login> {
            self.0.lock().unwrap().clone()
        }

        fn save(&self, l: Option<&Login>) -> Result<(), String> {
            *self.0.lock().unwrap() = l.cloned();
            Ok(())
        }
    }

    fn setup(name: &str, answer: impl Fn(&Request, usize, &str) -> Reply + Send + 'static) -> (YouTube, fake::Server, Arc<Library>) {
        let (lib, _) = sandbox(name);
        let lib = Arc::new(lib);
        let server = fake::serve(move |q, n, me| match q.path.as_str() {
            "/token" => (200, vec![], json!({ "access_token": "secret", "expires_in": 3600, "scope": SCOPE, "refresh_token": "r" }).to_string()),
            _ => answer(q, n, me),
        });
        let login = Login { refresh_token: "r".into(), channel: "Me".into() };
        let mut y = YouTube::new(lib.clone(), Box::new(Pocket(Mutex::new(Some(login)))));
        (y.api, y.tokens) = (server.url.clone(), server.url.clone());
        (y, server, lib)
    }

    fn record(lib: &Library, provider: &str, remote: &str) -> i64 {
        let u = Upload {
            id: 0,
            title: "Clip".into(),
            provider: provider.into(),
            remote: remote.into(),
            url: "https://youtu.be/x".into(),
            visibility: "unlisted".into(),
            made: 1,
            expires: None,
            gone: false,
            seconds: 30.0,
        };
        lib.add_upload(&u, 0).unwrap().id
    }

    #[test]
    fn only_touches_videos_that_cliper_uploaded() {
        let (y, server, lib) = setup("yt-own", |_, _, _| (204, vec![], String::new()));
        let mine = record(&lib, "youtube", "MINE");
        let other = record(&lib, "litterbox", "abc.mp4");
        for id in [other, 999, -1, 0] {
            assert!(y.delete(id).is_err() && y.set_visibility(id, "public").is_err());
        }
        assert!(server.log.lock().unwrap().is_empty(), "unknown videos must not even cause a request");

        y.delete(mine).unwrap();
        let log = server.log.lock().unwrap();
        let calls: Vec<_> = log.iter().filter(|q| q.path != "/token").map(|q| format!("{} {}", q.method, q.path)).collect();
        assert_eq!(calls, ["DELETE /youtube/v3/videos?id=MINE"]);
        drop(log);
        assert!(lib.upload(mine).unwrap().unwrap().gone);
        assert_eq!(y.delete(mine).unwrap_err(), GONE);
    }

    #[test]
    fn a_video_removed_elsewhere_is_marked_as_gone() {
        let (y, _s, lib) = setup("yt-gone", |q, _, _| match q.method.as_str() {
            "DELETE" => (404, vec![], json!({ "error": { "errors": [{ "reason": "videoNotFound" }] } }).to_string()),
            _ => (200, vec![], json!({ "items": [] }).to_string()),
        });
        let (a, b) = (record(&lib, "youtube", "A"), record(&lib, "youtube", "B"));
        y.delete(a).unwrap();
        assert_eq!(y.set_visibility(b, "private").unwrap_err(), GONE);
        assert!(lib.uploads().unwrap().iter().all(|u| u.gone));
    }

    #[test]
    fn changing_visibility_keeps_the_other_settings() {
        let (y, server, lib) = setup("yt-visibility", |q, _, _| match q.method.as_str() {
            "GET" => (200, vec![], json!({ "items": [{ "status": { "privacyStatus": "unlisted", "embeddable": false, "license": "youtube", "uploadStatus": "processed" } }] }).to_string()),
            // YouTube has the last word, whatever we asked for.
            _ => (200, vec![], json!({ "status": { "privacyStatus": "private" } }).to_string()),
        });
        let id = record(&lib, "youtube", "V");
        assert_eq!(y.set_visibility(id, "public").unwrap(), "private");
        assert_eq!(lib.upload(id).unwrap().unwrap().visibility, "private");
        let log = server.log.lock().unwrap();
        let sent: Value = serde_json::from_slice(&log.iter().find(|q| q.method == "PUT").unwrap().body).unwrap();
        assert_eq!(sent, json!({ "id": "V", "status": { "privacyStatus": "public", "embeddable": false, "license": "youtube" } }));
        assert!(log.iter().filter(|q| q.path != "/token").all(|q| q.header("authorization") == "Bearer secret"));
    }

    #[test]
    fn an_upload_survives_a_broken_connection() {
        let data: Vec<u8> = (0..500_000u32).map(|i| (i * 31 >> 3) as u8).collect();
        let half = data.len() / 2;
        let broken = AtomicBool::new(false);
        let (y, server, _lib) = setup("yt-upload", move |q, _, me| {
            if q.path.starts_with("/upload/") {
                return (200, vec![("location".into(), format!("{me}/place"))], String::new());
            }
            if q.path == "/place" && q.header("content-range").starts_with("bytes */") {
                return (308, vec![("range".into(), format!("bytes=0-{}", half - 1))], String::new());
            }
            if q.path == "/place" && !broken.swap(true, Relaxed) {
                return (0, vec![], String::new()); // hangs up in the middle
            }
            if q.path == "/place" {
                return (200, vec![], json!({ "id": "NEW", "status": { "privacyStatus": "unlisted" } }).to_string());
            }
            (200, vec![], json!({ "items": [{ "status": { "privacyStatus": "private" } }] }).to_string())
        });
        let file = std::env::temp_dir().join("cliper-tests").join("upload.mp4");
        std::fs::write(&file, &data).unwrap();
        let item = Item { file: &file, title: "A <b>title</b>", visibility: "unlisted", hours: 0 };
        let link = y.upload(&item, &Ticket::for_test()).unwrap();
        assert_eq!((link.url.as_str(), link.visibility.as_str()), ("https://youtu.be/NEW", "private"), "shows the real visibility");

        let log = server.log.lock().unwrap();
        let start: Value = serde_json::from_slice(&log.iter().find(|q| q.path.starts_with("/upload/")).unwrap().body).unwrap();
        assert_eq!(start["status"]["privacyStatus"], "unlisted", "YouTube would make it public without this");
        assert_eq!(start["snippet"]["title"], "A btitle/b");
        let puts: Vec<_> = log.iter().filter(|q| q.path == "/place").collect();
        assert_eq!(puts[2].header("content-range"), format!("bytes {half}-{}/{}", data.len() - 1, data.len()));
        assert_eq!([puts[0].body.as_slice(), puts[2].body.as_slice()].concat(), data);

        let wrong = Item { visibility: "", ..item };
        assert!(y.upload(&wrong, &Ticket::for_test()).is_err());
    }

    #[test]
    fn ended_access_asks_to_reconnect() {
        let (lib, _) = sandbox("yt-expired");
        let server = fake::serve(|_, _, _| (400, vec![], json!({ "error": "invalid_grant" }).to_string()));
        let login = Login { refresh_token: "old".into(), channel: "Me".into() };
        let lib = Arc::new(lib);
        let mut y = YouTube::new(lib.clone(), Box::new(Pocket(Mutex::new(Some(login)))));
        (y.api, y.tokens) = (server.url.clone(), server.url.clone());
        let id = record(&lib, "youtube", "V");
        assert_eq!(y.delete(id).unwrap_err(), RECONNECT);
        assert!(y.account().expired);
        assert!(!lib.upload(id).unwrap().unwrap().gone);
        y.disconnect().unwrap();
        assert_eq!(y.account().channel, None);
    }

    /// Signs in against a pretend Google. Returns the result and the page the browser shows.
    fn sign_in(name: &str, scope: &'static str, channels: (u16, Value)) -> (Result<String, String>, String, Account) {
        let (lib, _) = sandbox(name);
        let server = fake::serve(move |q, _, _| match q.path.as_str() {
            "/token" => (200, vec![], json!({ "access_token": "secret", "expires_in": 3600, "scope": scope, "refresh_token": "r" }).to_string()),
            _ => (channels.0, vec![], channels.1.to_string()),
        });
        let mut y = YouTube::new(Arc::new(lib), Box::new(Pocket(Mutex::new(None))));
        (y.api, y.tokens) = (server.url.clone(), server.url.clone());
        let (send, page) = std::sync::mpsc::channel();
        let result = y.connect(move |url| {
            let get = |key: &str| unescape(url.split(['?', '&']).find_map(|p| p.strip_prefix(key)).unwrap());
            let (back, state) = (get("redirect_uri="), get("state="));
            std::thread::spawn(move || {
                // Browsers ask for an icon too, and Google adds more than the code.
                let _ = net::agent().get(format!("{back}/favicon.ico")).call();
                let r = net::agent().get(format!("{back}/?state={state}&iss=https://accounts.google.com&code=4/0A%2Fb&scope={SCOPE}")).call();
                send.send(r.unwrap().body_mut().read_to_string().unwrap()).unwrap();
            });
        });
        (result, page.recv().unwrap(), y.account())
    }

    #[test]
    fn the_browser_only_says_connected_when_it_worked() {
        if CLIENT_ID.is_none_or(str::is_empty) {
            return; // built without a Google client
        }
        let channel = (200, json!({ "items": [{ "snippet": { "title": "My <b> channel" } }] }));
        let (r, page, account) = sign_in("yt-in", SCOPE, channel.clone());
        assert_eq!((r.as_deref(), account.channel.as_deref()), (Ok("My <b> channel"), Some("My <b> channel")));
        assert!(page.contains("<h1>Connected") && page.contains("My &lt;b> channel"), "{page}");

        let off = json!({ "error": { "message": "YouTube Data API v3 has not been used in project 7 before or it is disabled. Enable it by visiting https://console.developers.google.com/apis/api/youtube.googleapis.com/overview?project=7 then retry.", "errors": [{ "reason": "accessNotConfigured" }] } });
        for (name, scope, answer, words) in [
            ("yt-none", SCOPE, (200, json!({ "items": [] })), "no YouTube channel yet"),
            ("yt-off", SCOPE, (403, off), "overview?project=7"),
            ("yt-box", "openid", channel, "tick its box"),
            ("yt-401", SCOPE, (401, json!({})), "reconnect"),
        ] {
            let (r, page, account) = sign_in(name, scope, answer);
            let e = r.unwrap_err();
            assert!(e.contains(words), "{name}: {e}");
            assert!(page.contains("<h1>Not connected") && page.contains(words), "{name}: {page}");
            assert_eq!(account.channel, None);
        }
    }

    #[test]
    fn windows_keeps_the_sign_in() {
        let vault = WindowsVault("Cliper/Test");
        // Google allows refresh tokens of up to 512 bytes.
        let login = Login { refresh_token: "x".repeat(512), channel: "Ünïcode Канал 🎮".into() };
        vault.save(Some(&login)).unwrap();
        let kept = vault.load();
        vault.save(None).unwrap();
        assert_eq!(kept, Some(login));
        assert_eq!(vault.load(), None);
    }

    /// Talks to the real Google with a made-up sign-in: `cargo test -- --ignored google`
    #[test]
    #[ignore = "needs the internet"]
    fn google_understands_our_requests() {
        let (lib, _) = sandbox("yt-live");
        let y = YouTube::new(Arc::new(lib), Box::new(Pocket(Mutex::new(None))));
        let fields = [("grant_type", "authorization_code"), ("code", "4/made-up"), ("code_verifier", &"a".repeat(64)), ("redirect_uri", "http://127.0.0.1:50000")];
        assert_eq!(y.token(&fields), Ok(None), "the app is known, only the code is wrong");
        *y.access.lock().unwrap() = Some(("made-up".into(), Instant::now() + Duration::from_secs(60)));
        let (status, _) = y.call("GET", "channels?part=snippet&mine=true", None).unwrap();
        assert_eq!(status, 401);
    }

    #[test]
    fn only_our_own_sign_in_is_accepted() {
        assert_eq!(parse_return("GET /?state=s&code=4%2FabC&scope=x HTTP/1.1", "s"), Some(Ok("4/abC".into())));
        assert_eq!(parse_return("GET /?state=other&code=4 HTTP/1.1", "s"), None);
        assert_eq!(parse_return("GET /favicon.ico HTTP/1.1", "s"), None);
        assert!(matches!(parse_return("GET /?error=access_denied&state=s HTTP/1.1", "s"), Some(Err(_))));
    }
}
