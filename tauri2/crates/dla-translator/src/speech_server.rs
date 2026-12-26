//! The player's speech server (ADR 0112): any server with the
//! OpenAI-compatible `POST /v1/audio/transcriptions`, usually on the
//! player's own PC or network. Audio goes only to the address the player
//! set; its answer is untrusted text and is checked before any rule sees it.

use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use dla_application::{
    made_subtitles::{Heard, SpeechError, SpeechToText},
    subtitle_rules::{TimedText, read_timed_text},
};
use serde_json::Value;
use ureq::{Agent, SendBody};

// A long track can take many minutes on a home GPU, and the server hears
// one request at a time.
const TRANSCRIPTION_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
const LONGEST_ANSWER: u64 = 8 * 1024 * 1024;
const LONGEST_HEALTH: u64 = 64 * 1024;
const MOST_CUES: usize = 20_000;
const LONGEST_CUE: usize = 500;
const LONGEST_TRACK: f64 = 24.0 * 60.0 * 60.0;
/// The speech-detection threshold the published packs are made with.
const VOICE_THRESHOLD: &str = "0.18";
const BOUNDARY: &str = "dla-speech-boundary-5b2d40867f3a9c1e";
const SILENCE_RATE: u32 = 16_000;

/// The ways a transcription is asked for, in order. SRT is the timed
/// format most servers give; `vad_threshold` is a field some
/// servers know, which a strict server refuses, so it goes first and is
/// dropped when refused. `verbose_json` is OpenAI's own timed answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Way {
    SrtWithThreshold,
    Srt,
    VerboseJson,
    WebVtt,
}

const WAYS: [Way; 4] = [
    Way::SrtWithThreshold,
    Way::Srt,
    Way::VerboseJson,
    Way::WebVtt,
];

impl Way {
    fn format(self) -> &'static str {
        match self {
            Self::SrtWithThreshold | Self::Srt => "srt",
            Self::VerboseJson => "verbose_json",
            Self::WebVtt => "vtt",
        }
    }
}

enum Asked {
    /// The server refused this way of asking, or answered it without times:
    /// the next way may do.
    NotThisWay(SpeechError),
    Failed(SpeechError),
}

pub struct SpeechServer {
    agent: Agent,
    health_agent: Agent,
    endpoint: String,
    health: String,
    model: String,
    name: String,
    // The first way the server answered; later tracks start there.
    accepted: AtomicUsize,
}

impl SpeechServer {
    /// `address` is the server's base, with or without `/v1`, for example
    /// `http://127.0.0.1:8000`. `model` may be empty for a server that
    /// serves one model.
    pub fn new(address: &str, model: &str) -> Self {
        let base = address.trim().trim_end_matches('/');
        let base = base.strip_suffix("/v1").unwrap_or(base);
        let model = model.trim().to_owned();
        Self {
            agent: agent(TRANSCRIPTION_TIMEOUT),
            health_agent: agent(HEALTH_TIMEOUT),
            endpoint: format!("{base}/v1/audio/transcriptions"),
            health: format!("{base}/health"),
            name: if model.is_empty() {
                base.to_owned()
            } else {
                model.clone()
            },
            model,
            accepted: AtomicUsize::new(0),
        }
    }

    /// Sends one second of silence made here, never the player's audio,
    /// to see that the server answers with timed text.
    pub fn hear_silence(&self) -> Result<(), SpeechError> {
        let silence = silence_wav();
        self.ask_each_way(None, || {
            let size = silence.len() as u64;
            Ok((
                "wav",
                size,
                Box::new(Cursor::new(silence.clone())) as Box<dyn Read + Send>,
            ))
        })
        .map(|_| ())
    }

    /// Each way is asked with the hint first, then without: a refusal does
    /// not say what was refused, and only the same way answered without the
    /// hint shows that it was the hint.
    fn ask_each_way(
        &self,
        hint: Option<&str>,
        open: impl Fn() -> Result<(&'static str, u64, Box<dyn Read + Send>), SpeechError>,
    ) -> Result<Heard, SpeechError> {
        let first = self.accepted.load(Ordering::Relaxed).min(WAYS.len() - 1);
        let mut refused = None;
        for (at, way) in WAYS.iter().enumerate().skip(first) {
            let mut answer = None;
            if hint.is_some() {
                let (extension, size, audio) = open()?;
                match self.ask(*way, hint, extension, size, audio) {
                    Ok(cues) => answer = Some((cues, false)),
                    Err(Asked::Failed(error @ SpeechError::Unreachable(_))) => return Err(error),
                    Err(_) => {}
                }
            }
            if answer.is_none() {
                let (extension, size, audio) = open()?;
                match self.ask(*way, None, extension, size, audio) {
                    Ok(cues) => answer = Some((cues, hint.is_some())),
                    Err(Asked::NotThisWay(error)) => refused = Some(error),
                    Err(Asked::Failed(error)) => return Err(error),
                }
            }
            if let Some((cues, hint_refused)) = answer {
                self.accepted.store(at, Ordering::Relaxed);
                return Ok(Heard { cues, hint_refused });
            }
        }
        Err(refused.unwrap_or_else(|| {
            SpeechError::UnreadableReply("the server answered no way it was asked".to_owned())
        }))
    }

    fn ask(
        &self,
        way: Way,
        hint: Option<&str>,
        extension: &str,
        size: u64,
        audio: Box<dyn Read + Send>,
    ) -> Result<Vec<TimedText>, Asked> {
        let mut head = String::new();
        if !self.model.is_empty() {
            field(&mut head, "model", &self.model);
        }
        field(&mut head, "response_format", way.format());
        if way == Way::SrtWithThreshold {
            field(&mut head, "vad_threshold", VOICE_THRESHOLD);
        }
        if let Some(hint) = hint {
            field(&mut head, "prompt", hint);
        }
        head.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.{extension}\"\r\nContent-Type: {}\r\n\r\n",
            content_type(extension)
        ));
        let tail = format!("\r\n--{BOUNDARY}--\r\n");
        let length = head.len() as u64 + size + tail.len() as u64;
        let body = Cursor::new(head.into_bytes())
            .chain(audio)
            .chain(Cursor::new(tail.into_bytes()));
        let reply = self
            .agent
            .post(&self.endpoint)
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .header("Content-Length", length.to_string())
            .send(SendBody::from_owned_reader(body));
        let mut reply = match reply {
            Ok(reply) => reply,
            Err(ureq::Error::StatusCode(status @ (400 | 415 | 422))) => {
                return Err(Asked::NotThisWay(SpeechError::Refused(format!(
                    "HTTP {status}"
                ))));
            }
            Err(ureq::Error::StatusCode(status)) => {
                return Err(Asked::Failed(SpeechError::Refused(format!(
                    "HTTP {status}"
                ))));
            }
            Err(error) => return Err(Asked::Failed(SpeechError::Unreachable(error.to_string()))),
        };
        let text = reply
            .body_mut()
            .with_config()
            .limit(LONGEST_ANSWER)
            .read_to_string()
            .map_err(|error| Asked::Failed(SpeechError::UnreadableReply(error.to_string())))?;
        read_answer(&text)
    }
}

impl SpeechToText for SpeechServer {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn busy(&self) -> bool {
        let Ok(mut reply) = self.health_agent.get(&self.health).call() else {
            return false;
        };
        reply
            .body_mut()
            .with_config()
            .limit(LONGEST_HEALTH)
            .read_to_string()
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|health| health.get("busy").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    fn transcribe(&self, audio: &Path, hint: Option<&str>) -> Result<Heard, SpeechError> {
        let extension = audio
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .filter(|extension| {
                !extension.is_empty()
                    && extension.len() <= 5
                    && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            });
        let extension: &'static str = match extension.as_deref() {
            Some("mp3") => "mp3",
            Some("wav") => "wav",
            Some("flac") => "flac",
            Some("ogg") => "ogg",
            Some("opus") => "opus",
            Some("m4a") => "m4a",
            _ => "bin",
        };
        self.ask_each_way(hint, || {
            let file = File::open(audio).map_err(|error| SpeechError::Audio(error.to_string()))?;
            let size = file
                .metadata()
                .map_err(|error| SpeechError::Audio(error.to_string()))?
                .len();
            Ok((extension, size, Box::new(file) as Box<dyn Read + Send>))
        })
    }
}

fn agent(timeout: Duration) -> Agent {
    let config = Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .max_redirects(0)
        .build();
    Agent::new_with_config(config)
}

fn field(head: &mut String, name: &str, value: &str) {
    head.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
    ));
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

/// The server's answer as cues: SRT or WebVTT, or OpenAI's JSON with
/// segments. An answer without times is a sign the server ignored the
/// format asked for.
fn read_answer(text: &str) -> Result<Vec<TimedText>, Asked> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let cues = if text.starts_with('{') {
        let answer = serde_json::from_str::<Value>(text)
            .map_err(|error| Asked::Failed(SpeechError::UnreadableReply(error.to_string())))?;
        let Some(segments) = answer.get("segments").and_then(Value::as_array) else {
            return Err(Asked::NotThisWay(SpeechError::UnreadableReply(
                "the answer has no times".to_owned(),
            )));
        };
        segments
            .iter()
            .filter_map(|segment| {
                Some(TimedText {
                    start: segment.get("start")?.as_f64()?,
                    end: segment.get("end")?.as_f64()?,
                    text: segment.get("text")?.as_str()?.to_owned(),
                })
            })
            .collect()
    } else if text.is_empty() {
        Vec::new()
    } else if text.contains("-->") {
        read_timed_text(text)
    } else {
        return Err(Asked::NotThisWay(SpeechError::UnreadableReply(
            "the answer has no times".to_owned(),
        )));
    };
    checked(cues).map_err(Asked::Failed)
}

/// Cues with times that make sense and plain text: no markup, no control
/// characters, no endless line.
fn checked(cues: Vec<TimedText>) -> Result<Vec<TimedText>, SpeechError> {
    if cues.len() > MOST_CUES {
        return Err(SpeechError::UnreadableReply(format!(
            "the answer has more than {MOST_CUES} cues"
        )));
    }
    Ok(cues
        .into_iter()
        .filter(|cue| {
            cue.start.is_finite()
                && cue.end.is_finite()
                && 0.0 <= cue.start
                && cue.start <= cue.end
                && cue.end <= LONGEST_TRACK
        })
        .map(|cue| TimedText {
            text: plain(&cue.text),
            ..cue
        })
        .collect())
}

fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let characters = text.chars().collect::<Vec<_>>();
    let mut at = 0;
    while at < characters.len() {
        let character = characters[at];
        if let Some(length) = markup_length(&characters[at..]) {
            at += length;
            continue;
        }
        if character == '\n' || !character.is_control() {
            out.push(character);
        }
        at += 1;
    }
    out.chars().take(LONGEST_CUE).collect()
}

/// The length of a tag such as `<i>`, `</c>` or `<00:01.000>`, or of a
/// style override such as `{\an8}`, at the start of the text.
fn markup_length(text: &[char]) -> Option<usize> {
    let (open, close) = match text.first()? {
        '<' if text
            .get(1)
            .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '/') =>
        {
            ('<', '>')
        }
        '{' if text.get(1) == Some(&'\\') => ('{', '}'),
        _ => return None,
    };
    text.iter()
        .take(64)
        .skip(1)
        .position(|character| *character == close || *character == open)
        .filter(|&at| text[at + 1] == close)
        .map(|at| at + 2)
}

/// One second of silence as a 16-bit mono WAV file.
fn silence_wav() -> Vec<u8> {
    let data = SILENCE_RATE * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SILENCE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SILENCE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.resize(44 + data as usize, 0);
    wav
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    use super::*;

    /// A one-shot server per answer: each request's head and body go back
    /// through the channel.
    fn serve(answers: Vec<(u16, &'static str)>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let (sent, received) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in answers {
                let (stream, _) = listener.accept().expect("request");
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().expect("length");
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body_bytes = vec![0; length];
                reader.read_exact(&mut body_bytes).expect("body");
                sent.send(format!("{head}{}", String::from_utf8_lossy(&body_bytes)))
                    .expect("send");
                let mut stream = reader.into_inner();
                write!(
                    stream,
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("answer");
            }
        });
        (address, received)
    }

    #[test]
    fn sends_the_file_as_multipart_and_reads_srt() {
        let (address, requests) = serve(vec![(
            200,
            "1\n00:00:01,000 --> 00:00:02,500\n<i>こんにちは</i>\n\n",
        )]);
        let server = SpeechServer::new(&format!("{address}/v1/"), "anime-whisper");
        let folder = tempfile::tempdir().expect("folder");
        let audio = folder.path().join("track one.MP3");
        std::fs::write(&audio, b"ID3 not really audio").expect("audio");

        let heard = server.transcribe(&audio, None).expect("cues");
        assert!(!heard.hint_refused);
        assert_eq!(
            heard.cues,
            [TimedText {
                start: 1.0,
                end: 2.5,
                text: "こんにちは".to_owned()
            }]
        );
        let request = requests.recv().expect("request");
        assert!(request.starts_with("POST /v1/audio/transcriptions HTTP/1.1"));
        assert!(request.contains("name=\"model\"\r\n\r\nanime-whisper\r\n"));
        assert!(request.contains("name=\"response_format\"\r\n\r\nsrt\r\n"));
        assert!(request.contains("name=\"vad_threshold\"\r\n\r\n0.18\r\n"));
        assert!(request.contains(
            "filename=\"audio.mp3\"\r\nContent-Type: audio/mpeg\r\n\r\nID3 not really audio\r\n"
        ));
        assert!(!request.contains("track one"));
        assert!(!request.contains("name=\"prompt\""));
        assert_eq!(server.name(), "anime-whisper");
    }

    #[test]
    fn drops_the_extra_field_then_asks_for_segments_when_refused() {
        let (address, requests) = serve(vec![
            (400, "{\"error\":\"unknown field\"}"),
            (422, "{\"error\":\"srt\"}"),
            (
                200,
                "{\"text\":\"x\",\"segments\":[{\"start\":0.5,\"end\":1.0,\"text\":\"はい\"},{\"start\":3.0,\"end\":2.0,\"text\":\"逆\"}]}",
            ),
            (
                200,
                "{\"segments\":[{\"start\":4.0,\"end\":5.0,\"text\":\"\\u0007ね{\\\\an8}\"}]}",
            ),
        ]);
        let server = SpeechServer::new(&address, "");
        server.hear_silence().expect("silence");
        let formats = (0..3)
            .map(|_| requests.recv().expect("request"))
            .map(|request| {
                (
                    request.contains("vad_threshold"),
                    request
                        .split("name=\"response_format\"\r\n\r\n")
                        .nth(1)
                        .unwrap()[..3]
                        .to_owned(),
                    request.contains("name=\"model\""),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            formats,
            [
                (true, "srt".to_owned(), false),
                (false, "srt".to_owned(), false),
                (false, "ver".to_owned(), false),
            ]
        );

        let folder = tempfile::tempdir().expect("folder");
        let audio = folder.path().join("a.wav");
        std::fs::write(&audio, b"RIFF").expect("audio");
        let heard = server.transcribe(&audio, None).expect("cues");
        assert_eq!(heard.cues[0].text, "ね");
        assert!(requests.recv().expect("request").contains("verbose_json"));
    }

    const HEARD: &str = "1\n00:00:01,000 --> 00:00:02,500\nはい\n\n";

    /// What each request to a server with these answers carried, as whether
    /// it had the threshold and its hint, and what came of a track.
    fn hear_hinted(answers: Vec<(u16, &'static str)>) -> (Vec<(bool, Option<String>)>, Heard) {
        let asked = answers.len();
        let (address, requests) = serve(answers);
        let folder = tempfile::tempdir().expect("folder");
        let audio = folder.path().join("a.mp3");
        std::fs::write(&audio, b"ID3 whole file").expect("audio");
        let heard = SpeechServer::new(&address, "")
            .transcribe(&audio, Some("星見亭、鈴"))
            .expect("cues");
        let requests = (0..asked)
            .map(|_| requests.recv().expect("request"))
            .map(|request| {
                assert!(request.contains("ID3 whole file"));
                (
                    request.contains("vad_threshold"),
                    request
                        .split("name=\"prompt\"\r\n\r\n")
                        .nth(1)
                        .and_then(|rest| rest.split("\r\n").next())
                        .map(str::to_owned),
                )
            })
            .collect();
        (requests, heard)
    }

    #[test]
    fn sends_the_words_as_the_prompt() {
        let (requests, heard) = hear_hinted(vec![(200, HEARD)]);
        assert_eq!(requests, [(true, Some("星見亭、鈴".to_owned()))]);
        assert!(!heard.hint_refused);
        assert_eq!(heard.cues.len(), 1);
    }

    #[test]
    fn asks_once_without_the_words_when_the_server_refuses_them() {
        for status in [400, 422, 500] {
            let (requests, heard) = hear_hinted(vec![(status, ""), (200, HEARD)]);
            assert_eq!(
                requests,
                [(true, Some("星見亭、鈴".to_owned())), (true, None)]
            );
            assert!(heard.hint_refused);
            assert_eq!(heard.cues.len(), 1);
        }
    }

    #[test]
    fn keeps_the_words_when_another_field_was_the_one_refused() {
        let (requests, heard) = hear_hinted(vec![(400, ""), (400, ""), (200, HEARD)]);
        let words = Some("星見亭、鈴".to_owned());
        assert_eq!(
            requests,
            [(true, words.clone()), (true, None), (false, words)]
        );
        assert!(!heard.hint_refused);
    }

    #[test]
    fn tells_an_unreachable_server_from_an_unusable_answer() {
        let (address, _requests) = serve(vec![(200, "just text, no times")]);
        let server = SpeechServer::new(&address, "");
        assert!(matches!(
            server.hear_silence(),
            Err(SpeechError::UnreadableReply(_)) | Err(SpeechError::Unreachable(_))
        ));
        let closed = SpeechServer::new("http://127.0.0.1:9", "");
        assert!(matches!(
            closed.hear_silence(),
            Err(SpeechError::Unreachable(_))
        ));
        let (address, _requests) = serve(vec![(500, "")]);
        assert_eq!(
            SpeechServer::new(&address, "").hear_silence(),
            Err(SpeechError::Refused("HTTP 500".to_owned()))
        );
    }

    #[test]
    fn makes_a_second_of_silence_as_a_wave_file() {
        let wav = silence_wav();
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(&wav[..4], b"RIFF");
        assert!(wav[44..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn keeps_cue_text_plain() {
        assert_eq!(plain("<c.yellow>はい</c> <00:01.000>ね"), "はい ね");
        assert_eq!(plain("{\\an8}上に\u{0}"), "上に");
        assert_eq!(plain("a < b > c"), "a < b > c");
        assert_eq!(plain(&"あ".repeat(600)).chars().count(), LONGEST_CUE);
    }
}
