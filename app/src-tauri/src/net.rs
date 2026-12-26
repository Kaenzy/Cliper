//! Web requests. Uploads are streamed from disk, report progress and can be cancelled.

use crate::jobs::Ticket;
use crate::media::CANCELLED;
use std::io::Read;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::OnceLock;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

/// Uses the encryption and the certificates that come with Windows.
pub fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
            .http_status_as_error(false)
            // Nobody we talk to redirects. YouTube uses code 308 for "continue here" instead.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent("Cliper")
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(120)))
            .timeout_recv_body(Some(Duration::from_secs(60)))
            .build()
            .into()
    })
}

/// Passes data through while counting it.
pub struct Meter<'a, R> {
    pub inner: R,
    pub sent: u64,
    pub total: u64,
    pub ticket: &'a Ticket,
}

impl<R: Read> Read for Meter<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.ticket.cancel.load(Relaxed) {
            return Err(std::io::Error::other(CANCELLED));
        }
        let n = self.inner.read(buf)?;
        self.sent += n as u64;
        self.ticket.progress(self.sent as f64 / self.total.max(1) as f64);
        Ok(n)
    }
}

/// Turns a connection problem into something a person can act on.
pub fn explain(e: ureq::Error) -> String {
    match e {
        ureq::Error::Io(e) if e.to_string().contains(CANCELLED) => CANCELLED.into(),
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => "No internet connection, or the site is down.".into(),
        ureq::Error::Timeout(_) => "The connection was too slow or got lost.".into(),
        e => format!("The connection failed ({e})."),
    }
}

/// Random text for names that must not give anything away.
pub fn random(len: usize) -> String {
    const SET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut b = vec![0u8; len];
    getrandom::fill(&mut b).expect("Windows has no random numbers");
    b.iter().map(|v| SET[*v as usize % 32] as char).collect()
}

/// Encodes text for use in a web address or a form.
pub fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
pub mod fake {
    //! A tiny web server for tests.

    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug, Default)]
    pub struct Request {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Request {
        pub fn header(&self, name: &str) -> &str {
            self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v)
        }
    }

    /// Status, extra headers and body. Status 0 hangs up after reading half of the request.
    pub type Reply = (u16, Vec<(String, String)>, String);

    pub struct Server {
        pub url: String,
        pub log: Arc<Mutex<Vec<Request>>>,
    }

    pub fn serve(answer: impl Fn(&Request, usize, &str) -> Reply + Send + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log: Arc<Mutex<Vec<Request>>> = Arc::default();
        let (out, me) = (log.clone(), url.clone());
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut r = BufReader::new(s);
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = line.split(' ');
                let mut q = Request { method: parts.next().unwrap().into(), path: parts.next().unwrap().into(), ..Default::default() };
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let Some((k, v)) = h.trim().split_once(": ") else { break };
                    q.headers.push((k.into(), v.into()));
                }
                let len: usize = q.header("content-length").parse().unwrap_or(0);
                let n = out.lock().unwrap().len();
                let (status, headers, body) = answer(&q, n, &me);
                q.body = vec![0; if status == 0 { len / 2 } else { len }];
                r.read_exact(&mut q.body).unwrap();
                out.lock().unwrap().push(q);
                if status == 0 {
                    continue;
                }
                let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
                let _ = write!(r.get_mut(), "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}", body.len());
            }
        });
        Server { url, log }
    }
}
