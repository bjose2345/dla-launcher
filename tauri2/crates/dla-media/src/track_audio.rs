//! A voice track's audio as subtitles are made from it (ADR 0112): of the
//! copies of one recording (the same name in `mp3/` and `wav/`), the
//! smallest is sent to the speech server and the best is measured for
//! speech, as for the published packs. The measure is theirs too:
//! speech-band (250 to 4000 Hz) energy of 32 ms windows every 10 ms of the
//! track at 16 kHz.

use std::{
    f64::consts::PI,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use dla_application::{
    made_subtitles::{TrackAudio, TrackFiles},
    paths::resolve_within,
    subtitle_rules::{ACTIVITY_HOP, SpeechActivity},
};
use dla_domain::installation::RelativePath;
use symphonia::core::{
    audio::sample::Sample,
    codecs::audio::AudioDecoderOptions,
    errors::Error as SymphoniaError,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

use crate::waveform::audio_duration;

const RATE: u32 = 16_000;
const WINDOW: usize = 512;
const HOP: usize = 160;
const LOWEST: f64 = 250.0;
const HIGHEST: f64 = 4_000.0;
const AUDIO_MAGIC: [&[u8]; 8] = [
    b"RIFF",
    b"ID3",
    b"fLaC",
    b"OggS",
    b"\xff\xfb",
    b"\xff\xf3",
    b"\xff\xf2",
    b"\xff\xfa",
];
// Taps on each side of a resampled sample, per 16 kHz sample.
const RESAMPLE_REACH: f64 = 8.0;

pub struct DesktopTrackAudio;

struct Copy {
    relative_path: RelativePath,
    path: PathBuf,
    size: u64,
    rank: u8,
}

impl TrackAudio for DesktopTrackAudio {
    fn files(
        &self,
        root_path: &str,
        track: &RelativePath,
        candidates: &[RelativePath],
    ) -> Option<TrackFiles> {
        let root = Path::new(root_path).canonicalize().ok()?;
        let own = resolve_within(&root, Path::new(track.as_str())).ok()?;
        let length = audio_duration(&own);
        let copies = candidates
            .iter()
            .filter_map(|candidate| {
                let path = resolve_within(&root, Path::new(candidate.as_str())).ok()?;
                let size = path
                    .metadata()
                    .ok()
                    .filter(|metadata| metadata.is_file())?
                    .len();
                let rank = rank(&path)?;
                let same = path == own
                    || length
                        .zip(audio_duration(&path))
                        .is_some_and(|(own, other)| own.abs_diff(other) <= 1_000.max(own / 100));
                same.then_some(Copy {
                    relative_path: candidate.clone(),
                    path,
                    size,
                    rank,
                })
            })
            .collect::<Vec<_>>();
        let upload = copies.iter().min_by_key(|copy| copy.size)?;
        let measure = copies.iter().min_by_key(|copy| copy.rank)?;
        Some(TrackFiles {
            upload: upload.path.clone(),
            measure: measure.path.clone(),
            copies: copies
                .iter()
                .filter(|copy| copy.relative_path != *track)
                .map(|copy| copy.relative_path.clone())
                .collect(),
        })
    }

    fn activity(&self, audio: &Path) -> Option<SpeechActivity> {
        let (samples, rate) = decode_mono(audio)?;
        let resampled = quantized(&resample(&samples, rate, RATE));
        Some(SpeechActivity::from_levels(
            &speech_levels(&resampled),
            ACTIVITY_HOP,
        ))
    }
}

/// How good a copy is to measure, lowest best; none when the file does not
/// start as audio does.
fn rank(path: &Path) -> Option<u8> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)?;
    let rank = match extension.as_str() {
        "wav" => 0,
        "flac" => 1,
        "ogg" | "opus" => 2,
        "m4a" => 3,
        "mp3" => 4,
        _ => return None,
    };
    let mut head = [0_u8; 8];
    let read = File::open(path).ok()?.read(&mut head).ok()?;
    let head = &head[..read];
    let audio = AUDIO_MAGIC.iter().any(|magic| head.starts_with(magic))
        || (rank == 3 && head.get(4..8) == Some(&b"ftyp"[..]));
    audio.then_some(rank)
}

/// The track's samples, its channels mixed to one, and its rate.
fn decode_mono(path: &Path) -> Option<(Vec<f32>, u32)> {
    let stream = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let parameters = track.codec_params.as_ref()?.audio()?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(parameters, &AudioDecoderOptions::default())
        .ok()?;
    let track_id = track.id;
    let mut interleaved = Vec::<f32>::new();
    let mut mono = Vec::<f32>::new();
    let mut rate = None;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(_) => return None,
        };
        if packet.track_id != track_id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(audio) => audio,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => return None,
        };
        rate.get_or_insert(audio.spec().rate());
        let channels = audio.spec().channels().count();
        if channels == 0 {
            continue;
        }
        interleaved.resize(audio.samples_interleaved(), f32::MID);
        audio.copy_to_slice_interleaved(&mut interleaved);
        mono.extend(
            interleaved
                .chunks_exact(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        );
    }
    let rate = rate.filter(|rate| *rate > 0)?;
    Some((mono, rate))
}

/// Windowed-sinc resampling to `to` Hz, low-passed below the lower of the
/// two Nyquist frequencies.
fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let cutoff = 0.95 * f64::from(from.min(to)) / f64::from(from);
    let reach = (RESAMPLE_REACH * step.max(1.0)).ceil() as isize;
    let count = (samples.len() as f64 / step).floor() as usize;
    let divisor = gcd(from, to);
    let phases = (to / divisor) as usize;
    let advance = (from / divisor) as usize;
    let taps = (0..phases)
        .map(|phase| {
            let offset = phase as f64 / phases as f64;
            let mut taps = (-reach + 1..=reach)
                .map(|tap| {
                    let distance = offset - tap as f64;
                    let window = 0.42
                        + 0.5 * (PI * distance / reach as f64).cos()
                        + 0.08 * (2.0 * PI * distance / reach as f64).cos();
                    if distance.abs() >= reach as f64 {
                        0.0
                    } else {
                        cutoff * sinc(cutoff * distance) * window
                    }
                })
                .collect::<Vec<_>>();
            let sum = taps.iter().sum::<f64>();
            if sum.abs() > f64::EPSILON {
                for tap in &mut taps {
                    *tap /= sum;
                }
            }
            taps
        })
        .collect::<Vec<_>>();
    (0..count)
        .map(|at| {
            let position = at * advance;
            let base = (position / phases) as isize;
            let taps = &taps[position % phases];
            let mut value = 0.0;
            for (tap, weight) in (-reach + 1..=reach).zip(taps) {
                let index = base + tap;
                if index >= 0
                    && let Some(sample) = samples.get(index as usize)
                {
                    value += f64::from(*sample) * weight;
                }
            }
            value as f32
        })
        .collect()
}

fn sinc(value: f64) -> f64 {
    if value.abs() < 1e-12 {
        1.0
    } else {
        (PI * value).sin() / (PI * value)
    }
}

fn gcd(mut first: u32, mut second: u32) -> u32 {
    while second != 0 {
        (first, second) = (second, first % second);
    }
    first
}

/// The samples as 16-bit audio holds them, as the published packs' measure reads them.
fn quantized(samples: &[f32]) -> Vec<f64> {
    samples
        .iter()
        .map(|sample| {
            (f64::from(*sample) * 32_768.0)
                .round()
                .clamp(-32_768.0, 32_767.0)
                / 32_768.0
        })
        .collect()
}

/// The speech-band level of each frame, in decibels.
fn speech_levels(samples: &[f64]) -> Vec<f64> {
    if samples.len() < WINDOW {
        return Vec::new();
    }
    let frames = 1 + (samples.len() - WINDOW) / HOP;
    let window = (0..WINDOW)
        .map(|at| 0.5 - 0.5 * (2.0 * PI * at as f64 / (WINDOW - 1) as f64).cos())
        .collect::<Vec<_>>();
    let bin = f64::from(RATE) / WINDOW as f64;
    let band = (0..=WINDOW / 2)
        .filter(|at| {
            let frequency = *at as f64 * bin;
            (LOWEST..=HIGHEST).contains(&frequency)
        })
        .collect::<Vec<_>>();
    let fourier = Fourier::new(WINDOW);
    let mut real = vec![0.0; WINDOW];
    let mut imaginary = vec![0.0; WINDOW];
    (0..frames)
        .map(|frame| {
            let start = frame * HOP;
            for at in 0..WINDOW {
                real[at] = samples[start + at] * window[at];
                imaginary[at] = 0.0;
            }
            fourier.transform(&mut real, &mut imaginary);
            let energy = band
                .iter()
                .map(|&at| real[at] * real[at] + imaginary[at] * imaginary[at])
                .sum::<f64>();
            10.0 * (energy + 1e-12).log10()
        })
        .collect()
}

/// An in-place radix-2 fast Fourier transform of one size.
struct Fourier {
    size: usize,
    cosines: Vec<f64>,
    sines: Vec<f64>,
}

impl Fourier {
    fn new(size: usize) -> Self {
        let half = size / 2;
        Self {
            size,
            cosines: (0..half)
                .map(|at| (2.0 * PI * at as f64 / size as f64).cos())
                .collect(),
            sines: (0..half)
                .map(|at| -(2.0 * PI * at as f64 / size as f64).sin())
                .collect(),
        }
    }

    fn transform(&self, real: &mut [f64], imaginary: &mut [f64]) {
        let size = self.size;
        let mut target = 0;
        for at in 1..size {
            let mut bit = size >> 1;
            while target & bit != 0 {
                target ^= bit;
                bit >>= 1;
            }
            target |= bit;
            if at < target {
                real.swap(at, target);
                imaginary.swap(at, target);
            }
        }
        let mut length = 2;
        while length <= size {
            let stride = size / length;
            for start in (0..size).step_by(length) {
                for at in 0..length / 2 {
                    let (cos, sin) = (self.cosines[at * stride], self.sines[at * stride]);
                    let (even, odd) = (start + at, start + at + length / 2);
                    let odd_real = real[odd] * cos - imaginary[odd] * sin;
                    let odd_imaginary = real[odd] * sin + imaginary[odd] * cos;
                    real[odd] = real[even] - odd_real;
                    imaginary[odd] = imaginary[even] - odd_imaginary;
                    real[even] += odd_real;
                    imaginary[even] += odd_imaginary;
                }
            }
            length <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn wave(rate: u32, samples: &[i16]) -> Vec<u8> {
        let data = (samples.len() * 2) as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&rate.to_le_bytes());
        bytes.extend_from_slice(&(rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    /// One second of quiet, one of a 1 kHz tone, one of quiet.
    fn tone_between_quiet(rate: u32) -> Vec<i16> {
        (0..rate * 3)
            .map(|at| {
                let seconds = f64::from(at) / f64::from(rate);
                let level = if (1.0..2.0).contains(&seconds) {
                    8_000.0
                } else {
                    3.0
                };
                (level * (2.0 * PI * 1_000.0 * seconds).sin()) as i16
            })
            .collect()
    }

    #[test]
    fn finds_speech_where_the_band_is_loud() {
        let folder = tempfile::tempdir().expect("folder");
        for rate in [16_000, 44_100, 48_000] {
            let path = folder.path().join(format!("tone-{rate}.wav"));
            fs::write(&path, wave(rate, &tone_between_quiet(rate))).expect("wave");
            let activity = DesktopTrackAudio.activity(&path).expect("activity");
            assert_eq!(activity.hop, ACTIVITY_HOP);
            assert!(
                (296..=298).contains(&activity.frames.len()),
                "{rate}: {}",
                activity.frames.len()
            );
            assert!(
                activity.frames[110..190].iter().all(|spoken| *spoken),
                "{rate}"
            );
            assert!(
                !activity.frames[..90].iter().any(|spoken| *spoken),
                "{rate}"
            );
            assert!(
                !activity.frames[210..].iter().any(|spoken| *spoken),
                "{rate}"
            );
        }
    }

    #[test]
    fn sends_the_smallest_copy_and_measures_the_best() {
        let folder = tempfile::tempdir().expect("folder");
        fs::create_dir_all(folder.path().join("wav")).expect("wav folder");
        fs::create_dir_all(folder.path().join("small")).expect("small folder");
        fs::create_dir_all(folder.path().join("other")).expect("other folder");
        let tone = tone_between_quiet(16_000);
        fs::write(folder.path().join("wav/01.wav"), wave(16_000, &tone)).expect("wav");
        fs::write(
            folder.path().join("small/01.wav"),
            wave(8_000, &tone[..24_000]),
        )
        .expect("small");
        fs::write(
            folder.path().join("other/01.wav"),
            wave(8_000, &tone[..8_000]),
        )
        .expect("other");
        fs::write(folder.path().join("01.mp3"), b"not audio at all").expect("fake");
        let root = folder.path().to_string_lossy().into_owned();
        let path = |name: &str| RelativePath::parse(name).expect("path");

        let files = DesktopTrackAudio
            .files(
                &root,
                &path("wav/01.wav"),
                &[
                    path("wav/01.wav"),
                    path("small/01.wav"),
                    path("other/01.wav"),
                    path("01.mp3"),
                ],
            )
            .expect("files");
        let canonical = folder.path().canonicalize().expect("root");
        assert_eq!(files.upload, canonical.join("small/01.wav"));
        assert_eq!(files.measure, canonical.join("wav/01.wav"));
        assert_eq!(files.copies, [path("small/01.wav")]);
    }

    #[test]
    fn transforms_as_a_direct_fourier_sum_does() {
        let size = 16;
        let signal = (0..size)
            .map(|at| ((at * 7) % 5) as f64 - 2.0)
            .collect::<Vec<_>>();
        let mut real = signal.clone();
        let mut imaginary = vec![0.0; size];
        Fourier::new(size).transform(&mut real, &mut imaginary);
        for bin in 0..size {
            let (mut expected_real, mut expected_imaginary) = (0.0, 0.0);
            for (at, value) in signal.iter().enumerate() {
                let angle = -2.0 * PI * (bin * at) as f64 / size as f64;
                expected_real += value * angle.cos();
                expected_imaginary += value * angle.sin();
            }
            assert!((real[bin] - expected_real).abs() < 1e-9);
            assert!((imaginary[bin] - expected_imaginary).abs() < 1e-9);
        }
    }
}
