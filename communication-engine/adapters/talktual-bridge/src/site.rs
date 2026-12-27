//! The built Talktual page, served by the bridge itself (`--site DIR`), so
//! that a hosting service needs one service and one address for page and
//! engine. Off by default: without it the bridge speaks WebSocket only.
//!
//! The files are read once, at start; a request can only name one of them.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Longest request head that is read.
const MAX_HEAD: usize = 16 * 1024;
/// Longest a client may take to send it.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the bare address leads: the page opens on the engine's test.
const START: &str = "/index.html#/engine";

/// The files of the page by request path.
pub(crate) struct Site(BTreeMap<String, Vec<u8>>);

impl Site {
    pub(crate) fn load(dir: &Path) -> std::io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut folders = vec![(dir.to_owned(), String::new())];
        while let Some((folder, at)) = folders.pop() {
            for entry in std::fs::read_dir(folder)? {
                let entry = entry?;
                let path = format!("{at}/{}", entry.file_name().to_string_lossy());
                if entry.file_type()?.is_dir() {
                    folders.push((entry.path(), path));
                } else {
                    files.insert(path, std::fs::read(entry.path())?);
                }
            }
        }
        if !files.contains_key("/index.html") {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        Ok(Self(files))
    }

    /// Answer a plain HTTP request whose head was peeked at, and close.
    pub(crate) async fn answer(&self, mut tcp: TcpStream, head: &str) -> std::io::Result<()> {
        // Take the request off the socket, or closing it could cut the answer.
        tcp.read_exact(&mut vec![0; head.len()]).await?;
        let mut words = head.split_ascii_whitespace();
        let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        let path = target.split(['?', '#']).next().unwrap_or("");
        let (status, kind, body): (_, _, &[u8]) = match (method, self.0.get(path)) {
            ("GET" | "HEAD", Some(file)) => ("200 OK", content_type(path), file),
            ("GET" | "HEAD", None) if path == "/" => ("302 Found", "text/plain", b""),
            ("GET" | "HEAD", None) => ("404 Not Found", "text/plain", b"not found"),
            _ => ("405 Method Not Allowed", "text/plain", b"not allowed"),
        };
        // Built assets carry a hash in their name; everything else may change.
        let cache = if path.starts_with("/assets/") && status == "200 OK" {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        let location = match status {
            "302 Found" => format!("Location: {START}\r\n"),
            _ => String::new(),
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\n{location}Content-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
            body.len()
        );
        tcp.write_all(answer.as_bytes()).await?;
        if method != "HEAD" {
            tcp.write_all(body).await?;
        }
        tcp.shutdown().await
    }
}

/// The request head, left on the socket for whoever handles it.
pub(crate) async fn peek_head(tcp: &TcpStream) -> Option<String> {
    let read = async {
        let mut buf = vec![0; MAX_HEAD];
        loop {
            let n = tcp.peek(&mut buf).await.ok()?;
            if let Some(end) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                return String::from_utf8(buf[..end + 4].to_vec()).ok();
            }
            if n == 0 || n == MAX_HEAD {
                return None;
            }
            // `peek` returns at once while a part of the head is waiting.
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(HEAD_TIMEOUT, read).await.ok()?
}

/// Whether the client asks for a WebSocket.
pub(crate) fn is_websocket(head: &str) -> bool {
    head.lines().any(|l| {
        l.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("upgrade") && value.trim().eq_ignore_ascii_case("websocket")
        })
    })
}

/// Whether `origin` is the address the request was sent to.
pub(crate) fn same_address(origin: &str, host: Option<&str>) -> bool {
    let at = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"));
    at.is_some() && at == host
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map_or("html", |(_, ext)| ext) {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}
