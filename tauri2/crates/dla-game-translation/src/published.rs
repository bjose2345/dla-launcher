//! A small published file at its address and as the launcher keeps it, and
//! the single work files it is made of: shared by the cheat sheets
//! (ADR 0073) and the places of add-ons (ADR 0121).

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use dla_application::published::PublishedEntry;

use crate::replace;

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
// An entry is a few hundred bytes; this holds several thousand.
const MOST_BYTES: u64 = 4 << 20;

/// The launcher's copy of the file it last fetched.
pub(crate) struct KeptFile(PathBuf);

impl KeptFile {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    pub fn read(&self) -> Result<Option<String>, String> {
        match fs::read_to_string(&self.0) {
            Ok(published) => Ok(Some(published)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn write(&self, published: &str) -> Result<(), String> {
        if fs::read(&self.0).is_ok_and(|kept| kept == published.as_bytes()) {
            return Ok(());
        }
        if let Some(folder) = self.0.parent() {
            fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        replace(&self.0, published.as_bytes()).map_err(|error| error.to_string())
    }
}

pub(crate) struct PublishedFile {
    url: String,
    agent: ureq::Agent,
}

impl PublishedFile {
    pub fn at(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(FETCH_TIMEOUT))
                .build()
                .into(),
        }
    }

    pub fn fetch(&self) -> Result<String, String> {
        let mut response = self
            .agent
            .get(&self.url)
            .call()
            .map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MOST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err("the file is larger than expected".to_owned());
        }
        String::from_utf8(bytes).map_err(|error| error.to_string())
    }
}

/// The entries in the folder `works`, one file each and named by its work
/// (`<work code>.json`), with their files. Another dot in the name makes a
/// file beside an entry, which is none. `called` names an entry in a
/// message.
pub(crate) fn work_files<T: PublishedEntry>(
    works: &Path,
    called: &str,
) -> Result<Vec<(PathBuf, T)>, String> {
    let mut found = Vec::new();
    let entries = fs::read_dir(works).map_err(|error| format!("{}: {error}", works.display()))?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        let one = path
            .file_name()
            .and_then(|name| name.to_str()?.strip_suffix(".json"))
            .is_some_and(|stem| !stem.contains('.'));
        if !one {
            continue;
        }
        let entry = work_file::<T>(&path, called)?;
        found.push((path, entry));
    }
    Ok(found)
}

pub(crate) fn work_file<T: PublishedEntry>(path: &Path, called: &str) -> Result<T, String> {
    let named = |problem: &dyn std::fmt::Display| format!("{}: {problem}", path.display());
    let text = fs::read_to_string(path).map_err(|error| named(&error))?;
    let entry = serde_json::from_str::<T>(&text).map_err(|error| named(&error))?;
    if path.file_stem().and_then(|stem| stem.to_str()) != Some(entry.work()) {
        return Err(named(&format!("{called} is for {}", entry.work())));
    }
    Ok(entry)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    /// Answers each request with the next of `answers`: a status line and a
    /// body.
    pub(crate) fn site(answers: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        format!("http://{address}/file.json")
    }

    #[test]
    fn a_file_larger_than_any_is_refused() {
        let url = super::PublishedFile::at(&site(vec![
            ("200 OK", " ".repeat(super::MOST_BYTES as usize)),
            ("200 OK", " ".repeat(super::MOST_BYTES as usize + 1)),
        ]));
        assert!(url.fetch().is_ok());
        assert_eq!(url.fetch().unwrap_err(), "the file is larger than expected");
    }
}
