//! Downloads known in advance by their size and SHA-256: a file is whole or not there at all.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::files::beside;

/// A server that says nothing for so long is gone.
const STALL: Duration = Duration::from_secs(60);

/// A file somewhere on the internet, and what it must turn out to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub url: String,
    pub size: u64,
    /// In hexadecimal, lower case.
    pub sha256: String,
}

/// Why a file did not come. Never holds its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadError {
    /// No connection, or it broke off or went silent.
    Offline,
    /// The server's answer, such as 404.
    Refused(u16),
    /// Not the size or the SHA-256 it must have.
    NotWhole,
    NoSpace,
    /// The person changed their mind.
    Cancelled,
    /// The folder does not take the file.
    Disk(io::ErrorKind),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DownloadError::Offline => write!(f, "the connection failed"),
            DownloadError::Refused(status) => write!(f, "the server answered {status}"),
            DownloadError::NotWhole => write!(f, "the file did not arrive whole"),
            DownloadError::NoSpace => write!(f, "no space on the disk"),
            DownloadError::Cancelled => write!(f, "cancelled"),
            DownloadError::Disk(why) => write!(f, "the file could not be written: {why}"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// What the disk said; a reading from the net is told apart before.
impl From<io::Error> for DownloadError {
    fn from(e: io::Error) -> DownloadError {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => DownloadError::NoSpace,
            kind => DownloadError::Disk(kind),
        }
    }
}

/// Downloads `file` into `target`, whose folder is made when there is none. `progress` hears how many bytes
/// came and answers whether to go on. After a failure `target` is as it was, and nothing lies beside it.
pub fn fetch(
    file: &Pinned,
    target: &Path,
    progress: impl FnMut(u64) -> bool,
) -> Result<(), DownloadError> {
    fetch_within(file, target, STALL, progress)
}

fn fetch_within(
    file: &Pinned,
    target: &Path,
    stall: Duration,
    progress: impl FnMut(u64) -> bool,
) -> Result<(), DownloadError> {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        // A redirect does not lead from https to http.
        .https_only(file.url.starts_with("https://"))
        .timeout_resolve(Some(stall))
        .timeout_connect(Some(stall))
        .timeout_per_read(Some(stall))
        .timeout_per_write(Some(stall))
        .build()
        .new_agent();
    let answer = agent.get(&file.url).call().map_err(|e| match e {
        ureq::Error::StatusCode(status) => DownloadError::Refused(status),
        _ => DownloadError::Offline,
    })?;
    put_whole(file, answer.into_body().into_reader(), target, progress)
}

/// Copies `source` to `target` when it is just the file `file` tells of; false when it is not, or cannot be read.
pub fn copy_pinned(file: &Pinned, source: &Path, target: &Path) -> io::Result<bool> {
    let Ok(source) = File::open(source) else {
        return Ok(false);
    };
    match put_whole(file, source, target, |_| true) {
        Ok(()) => Ok(true),
        Err(DownloadError::NoSpace) => Err(io::ErrorKind::StorageFull.into()),
        Err(DownloadError::Disk(why)) => Err(why.into()),
        Err(_) => Ok(false),
    }
}

/// Through `<target>.part`, which takes the place of `target` once its size and hash are right.
fn put_whole(
    file: &Pinned,
    from: impl Read,
    target: &Path,
    progress: impl FnMut(u64) -> bool,
) -> Result<(), DownloadError> {
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = beside(target, ".part");
    // Made anew: a link standing there would lead the write to another file.
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut out = File::create_new(&part)?;
    let came = receive(file, from, &mut out, progress);
    drop(out);
    let done = came.and_then(|()| Ok(fs::rename(&part, target)?));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

fn receive(
    file: &Pinned,
    mut from: impl Read,
    out: &mut File,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<(), DownloadError> {
    let mut hash = Sha256::new();
    let mut got = 0;
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let n = match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(DownloadError::Offline),
        };
        got += n as u64;
        if got > file.size {
            return Err(DownloadError::NotWhole);
        }
        hash.update(&chunk[..n]);
        out.write_all(&chunk[..n])?;
        if !progress(got) {
            return Err(DownloadError::Cancelled);
        }
    }
    if got != file.size || hex(&hash.finalize()) != file.sha256 {
        return Err(DownloadError::NotWhole);
    }
    Ok(out.sync_all()?)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::{Shutdown, TcpListener};
    use std::path::PathBuf;
    use tempfile::TempDir;

    const SOON: Duration = Duration::from_millis(300);

    enum Then {
        Close,
        /// Says nothing more until the other side leaves.
        Silence,
    }

    fn body() -> Vec<u8> {
        b"a pinned file".repeat(5000)
    }

    fn ok(length: usize, body: &[u8]) -> Vec<u8> {
        let head =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    /// A server that gives each connection the next of `replies`; the address of a file on it.
    fn serve(replies: Vec<(Vec<u8>, Then)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (reply, then) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut asked = io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while asked.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                // The other side may leave before the end.
                let _ = stream.write_all(&reply);
                if let Then::Silence = then {
                    let _ = asked.read_line(&mut line);
                }
                let _ = stream.shutdown(Shutdown::Both);
            }
        });
        format!("http://{address}/file")
    }

    fn pinned(url: String) -> Pinned {
        Pinned {
            url,
            size: body().len() as u64,
            sha256: hex(&Sha256::digest(body())),
        }
    }

    fn place() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("models").join("file.bin");
        (dir, target)
    }

    fn left(target: &Path) -> Vec<String> {
        let Ok(names) = fs::read_dir(target.parent().unwrap()) else {
            return Vec::new();
        };
        names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    /// The outcome of one reply, which is to leave nothing behind and a file already there as it was.
    fn failed(reply: Vec<u8>, then: fn() -> Then, change: fn(&mut Pinned)) -> DownloadError {
        let mut file = pinned(serve(vec![(reply.clone(), then()), (reply, then())]));
        change(&mut file);
        let (_dir, target) = place();
        let first = fetch_within(&file, &target, SOON, |_| true).unwrap_err();
        assert_eq!(left(&target), [""; 0]);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "ready").unwrap();
        let second = fetch_within(&file, &target, SOON, |_| true).unwrap_err();
        assert_eq!(left(&target), ["file.bin"]);
        assert_eq!(fs::read(&target).unwrap(), b"ready");
        assert_eq!(first, second);
        first
    }

    #[test]
    fn a_file_that_arrived_whole_is_kept_and_its_bytes_are_counted() {
        let file = pinned(serve(vec![(ok(body().len(), &body()), Then::Close)]));
        let (_dir, target) = place();
        let mut counts = Vec::new();
        fetch(&file, &target, |got| {
            counts.push(got);
            true
        })
        .unwrap();
        assert_eq!(fs::read(&target).unwrap(), body());
        assert_eq!(left(&target), ["file.bin"]);
        assert_eq!(counts.last(), Some(&file.size));
        assert!(counts.is_sorted());
    }

    #[test]
    fn another_size_or_hash_leaves_nothing() {
        let same = |_: &mut Pinned| {};
        let fewer = ok(14, b"something else");
        assert_eq!(failed(fewer, || Then::Close, same), DownloadError::NotWhole);
        let more = [body(), body()].concat();
        let more = ok(more.len(), &more);
        assert_eq!(failed(more, || Then::Close, same), DownloadError::NotWhole);
        let whole = ok(body().len(), &body());
        assert_eq!(
            failed(whole, || Then::Close, |f| f.sha256 = "0".repeat(64)),
            DownloadError::NotWhole
        );
    }

    #[test]
    fn more_bytes_than_there_should_be_are_not_waited_for() {
        // Twice as long by its own word, and silent after one byte too many.
        let mut long = body();
        long.push(0);
        let reply = ok(body().len() * 2, &long);
        assert_eq!(
            failed(reply, || Then::Silence, |_| {}),
            DownloadError::NotWhole
        );
    }

    #[test]
    fn a_download_cut_off_or_gone_silent_leaves_nothing() {
        let half = &body()[..30_000];
        for then in [|| Then::Close, || Then::Silence] {
            assert_eq!(
                failed(ok(body().len(), half), then, |_| {}),
                DownloadError::Offline
            );
        }
        // Not even an answer.
        assert_eq!(
            failed(Vec::new(), || Then::Silence, |_| {}),
            DownloadError::Offline
        );
    }

    #[test]
    fn a_refusal_names_its_number() {
        for code in [404, 503] {
            let reply =
                format!("HTTP/1.1 {code} No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            assert_eq!(
                failed(reply.into_bytes(), || Then::Close, |_| {}),
                DownloadError::Refused(code)
            );
        }
    }

    #[test]
    fn no_server_is_offline() {
        let gone = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", gone.local_addr().unwrap());
        drop(gone);
        let (_dir, target) = place();
        let why = fetch_within(&pinned(url), &target, SOON, |_| true);
        assert_eq!(why, Err(DownloadError::Offline));
        assert_eq!(left(&target), [""; 0]);
    }

    #[test]
    fn a_redirect_is_followed() {
        let there = serve(vec![(ok(body().len(), &body()), Then::Close)]);
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: {there}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let file = pinned(serve(vec![(reply.into_bytes(), Then::Close)]));
        let (_dir, target) = place();
        fetch(&file, &target, |_| true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), body());
    }

    #[test]
    fn a_cancelled_download_leaves_nothing() {
        let file = pinned(serve(vec![(ok(body().len(), &body()), Then::Close)]));
        let (_dir, target) = place();
        let mut asked = 0;
        let why = fetch(&file, &target, |_| {
            asked += 1;
            false
        });
        assert_eq!(why, Err(DownloadError::Cancelled));
        assert_eq!(asked, 1);
        assert_eq!(left(&target), [""; 0]);
    }

    #[test]
    fn what_an_interrupted_download_left_is_no_obstacle() {
        let file = pinned(serve(vec![(ok(body().len(), &body()), Then::Close)]));
        let (_dir, target) = place();
        fs::create_dir(target.parent().unwrap()).unwrap();
        fs::write(beside(&target, ".part"), "a half").unwrap();
        fetch(&file, &target, |_| true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), body());
        assert_eq!(left(&target), ["file.bin"]);
    }

    #[test]
    fn a_disk_that_does_not_take_the_file_is_told_from_the_net() {
        let file = pinned(serve(vec![(ok(body().len(), &body()), Then::Close)]));
        let (dir, target) = place();
        fs::write(dir.path().join("models"), "a file in the folder's place").unwrap();
        let why = fetch(&file, &target, |_| true).unwrap_err();
        assert!(matches!(why, DownloadError::Disk(_)), "{why:?}");
        assert_eq!(
            DownloadError::from(io::Error::from(io::ErrorKind::StorageFull)),
            DownloadError::NoSpace
        );
    }

    #[test]
    fn an_error_names_no_address() {
        let (_dir, target) = place();
        let file = pinned("http://someone:secret@127.0.0.1:1/file".into());
        let why = fetch_within(&file, &target, SOON, |_| true).unwrap_err();
        assert!(!format!("{why} {why:?}").contains("secret"));
    }

    #[test]
    fn a_copy_is_checked_as_a_download_is() {
        let (dir, target) = place();
        let source = dir.path().join("old.bin");
        let file = pinned(String::new());
        assert!(!copy_pinned(&file, &source, &target).unwrap());
        for wrong in [&b"another file"[..], &vec![0; body().len()]] {
            fs::write(&source, wrong).unwrap();
            assert!(!copy_pinned(&file, &source, &target).unwrap());
            assert_eq!(left(&target), [""; 0]);
        }
        fs::write(&source, body()).unwrap();
        assert!(copy_pinned(&file, &source, &target).unwrap());
        assert_eq!(left(&target), ["file.bin"]);
        assert_eq!(fs::read(&target).unwrap(), body());
        assert_eq!(fs::read(&source).unwrap(), body());
    }
}
