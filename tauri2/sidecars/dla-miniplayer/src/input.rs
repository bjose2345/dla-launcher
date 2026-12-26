use std::io::BufRead;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

use crate::cover::{self, Cover};
use crate::protocol::{self, Incoming, Read, Skip, Track};

pub enum Input {
    Message(Incoming),
    Track(Track, Option<Cover>),
}

/// Reads stdin on a thread of its own. The channel closes when stdin ends, which ends the
/// program. Covers are read here, off the thread that draws.
pub fn start() -> UnboundedReceiver<Input> {
    let (sender, receiver) = unbounded();
    std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || read(std::io::stdin().lock(), &sender))
        .expect("a thread for stdin");
    receiver
}

fn read(mut stdin: impl BufRead, sender: &UnboundedSender<Input>) {
    let mut buffer = Vec::new();
    let mut number = 0u64;
    let mut skipped = 0u64;
    loop {
        number += 1;
        let line = match protocol::read_line(&mut stdin, &mut buffer) {
            Ok(Read::Line(line)) => line,
            Ok(Read::Skipped(reason)) => {
                skipped += 1;
                report(number, skipped, &reason);
                continue;
            }
            Ok(Read::End) | Err(_) => return,
        };
        let message = match protocol::parse(&line) {
            Ok(Some(message)) => message,
            Ok(None) => continue,
            Err(reason) => {
                skipped += 1;
                report(number, skipped, &reason);
                continue;
            }
        };
        let input = match message {
            Incoming::Track(track) => {
                let cover = track.cover.as_deref().and_then(|path| {
                    cover::load(path)
                        .inspect_err(|refused| {
                            eprintln!(
                                "dla-miniplayer: line {number}: cover not shown ({refused:?})"
                            );
                        })
                        .ok()
                });
                Input::Track(track, cover)
            }
            other => Input::Message(other),
        };
        if sender.unbounded_send(input).is_err() {
            return;
        }
    }
}

fn report(number: u64, skipped: u64, reason: &Skip) {
    eprintln!("dla-miniplayer: line {number} skipped ({reason:?}), {skipped} so far");
}
