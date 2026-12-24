//! Joins WAV files of any sample rates into one file of 24 bits, without a gap or an overlap:
//! `cargo run --release --example join_wavs -- 48000 output.wav first.wav second.wav`
//!
//! The files need the same number of channels, 1 or 2, and integer samples of 16, 24 or 32 bits.
mod support;

use std::{env, error::Error, fs, io::Write, sync::Arc};
use vernier_src::{Kernel, PhaseBank, Prototype, SnapClock, Stream, quantize};

struct Track {
    path: String,
    rate: u32,
    channels: usize,
    samples: Vec<f64>,
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [rate, target, sources @ ..] = &args[..] else {
        return Err("usage: join_wavs RATE output.wav input.wav...".into());
    };
    let rate: u32 = rate.parse()?;
    let mut tracks = Vec::new();
    for path in sources {
        let track = read_wav(path, &fs::read(path)?)
            .ok_or_else(|| format!("{path}: not a WAV file that this example can read"))?;
        tracks.push(track);
    }
    let channels = tracks.first().ok_or("no input files")?.channels;
    if tracks.iter().any(|t| t.channels != channels) {
        return Err("the files have different numbers of channels".into());
    }

    let kernel = Kernel::new(&Prototype::new(&support::lowpass(0.9, 1.0, 180.0), None)?)?;
    let mut clock = SnapClock::new(rate)?;
    let mut joined = Vec::new();
    // Neighbours of the same rate are one segment.
    let mut segments = tracks.chunk_by(|a, b| a.rate == b.rate).peekable();
    while let Some(segment) = segments.next() {
        let next_rate = segments.peek().map(|s| s[0].rate);
        let lengths: Vec<u64> = segment
            .iter()
            .map(|t| (t.samples.len() / channels) as u64)
            .collect();
        let plan = clock.advance(segment[0].rate, lengths.iter().sum(), next_rate)?;
        if segment[0].rate == rate {
            for track in segment {
                joined.extend_from_slice(&track.samples);
            }
        } else {
            let phase = plan.start().phase();
            let bank = PhaseBank::new(&kernel, segment[0].rate, rate, phase)?;
            let mut stream = Stream::new(Arc::new(bank), channels, &[])?;
            for track in segment {
                stream.push_into(&track.samples, &mut joined, None)?;
            }
            stream.finish_into(Some(plan.output_frames()), &mut joined, None)?;
        }
        for (track, frames) in segment.iter().zip(plan.track_spans(&lengths)?) {
            println!(
                "{}: {} Hz, output frames {}..{}",
                track.path, track.rate, frames.start, frames.end
            );
        }
    }

    let pcm = quantize(&joined, 24)?;
    println!("clipped samples: {}", pcm.clipped);
    // An existing file is not overwritten.
    fs::File::create_new(target)?.write_all(&wav(rate, channels as u16, &pcm.codes)?)?;
    Ok(())
}

fn read_wav(path: &str, file: &[u8]) -> Option<Track> {
    if file.get(..4)? != b"RIFF" || file.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut rest, mut format) = (&file[12..], None);
    loop {
        let size = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?) as usize;
        let body = &rest[8..];
        let body = &body[..size.min(body.len())];
        match &rest[..4] {
            b"fmt " => {
                let u16_at =
                    |i: usize| Some(u16::from_le_bytes(body.get(i..i + 2)?.try_into().ok()?));
                // 0xFFFE keeps the actual format in a longer header.
                let kind = match u16_at(0)? {
                    0xFFFE => u16_at(24)?,
                    kind => kind,
                };
                let rate = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
                let (channels, bits) = (usize::from(u16_at(2)?), usize::from(u16_at(14)?));
                if kind != 1 || !matches!(channels, 1 | 2) || !matches!(bits, 16 | 24 | 32) {
                    return None;
                }
                format = Some((rate, channels, bits / 8));
            }
            b"data" => {
                let (rate, channels, width) = format?;
                let sample = |b: &[u8]| {
                    let mut word = [0; 4];
                    word[4 - b.len()..].copy_from_slice(b);
                    f64::from(i32::from_le_bytes(word)) / 2_147_483_648.0
                };
                let whole = body.len() / (channels * width) * (channels * width);
                return Some(Track {
                    path: path.into(),
                    rate,
                    channels,
                    samples: body[..whole].chunks_exact(width).map(sample).collect(),
                });
            }
            _ => {}
        }
        rest = rest.get(8 + size.next_multiple_of(2)..)?;
    }
}

fn wav(rate: u32, channels: u16, codes: &[i32]) -> Result<Vec<u8>, Box<dyn Error>> {
    let size = u32::try_from(3 * codes.len()).map_err(|_| "too long for a WAV file")?;
    let pad = size % 2;
    let whole = size
        .checked_add(36 + pad)
        .ok_or("too long for a WAV file")?;
    let mut out = Vec::with_capacity(whole as usize + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&whole.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0");
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 3 * u32::from(channels)).to_le_bytes());
    out.extend_from_slice(&(3 * channels).to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.to_le_bytes());
    for code in codes {
        out.extend_from_slice(&code.to_le_bytes()[..3]);
    }
    out.resize(out.len() + pad as usize, 0);
    Ok(out)
}
