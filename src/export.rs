use audio2mp3_core::{Bitrate, EncoderConfig, Mp3Encoder};
use std::{
    fs::File,
    io::{Read, Seek, Write},
};

// Bound how far any one export can write between checks, even when another
// recording is consuming the same volume. Leave the capture reserve untouched.
pub struct ExportFile<'a> {
    pub file: File,
    dir: &'a std::path::Path,
    budget: usize,
}

impl<'a> ExportFile<'a> {
    pub fn new(file: File, dir: &'a std::path::Path) -> Self {
        Self {
            file,
            dir,
            budget: 0,
        }
    }
}

impl Write for ExportFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.budget == 0 {
            const CHUNK: usize = 4 * 1024 * 1024;
            crate::project::check_space(
                crate::windows::free_space(self.dir)?.saturating_sub(CHUNK as u64),
            )?;
            self.budget = CHUNK;
        }
        let n = self.file.write(&bytes[..bytes.len().min(self.budget)])?;
        self.budget -= n;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

impl Seek for ExportFile<'_> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn publish(
    input: &std::path::Path,
    output: &std::path::Path,
    encode: impl FnOnce(File, File) -> Result<(), Error>,
) -> std::io::Result<()> {
    let source = File::open(input)?;
    let file = File::create_new(output)?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| encode(source, file)))
        .unwrap_or_else(|_| Err("Encoder panicked".into()));
    if let Err(e) = result {
        let _ = std::fs::remove_file(output);
        return Err(std::io::Error::other(format!(
            "Export of {} failed ({e})",
            output.display()
        )));
    }
    Ok(())
}

#[test]
fn encoder_failure_removes_partial_output_and_preserves_pcm() {
    use std::fs;
    let temp = crate::session::tests::Temp::new();
    let pcm = temp.0.join("source.pcm");
    let out = temp.0.join("mix.mp3");
    fs::write(&pcm, b"unchanged").unwrap();
    let err = publish(&pcm, &out, |_, mut file| {
        file.write_all(b"partial")?;
        Err("injected failure".into())
    })
    .unwrap_err();
    assert!(err.to_string().contains("injected failure"));
    assert!(!out.exists());
    assert_eq!(fs::read(pcm).unwrap(), b"unchanged");
}

fn mp3_encode(
    mut pcm: impl Read,
    mut mp3: impl Write + Seek,
    channels: u8,
    kbps: u16,
    mut remaining: u64,
) -> Result<(), Error> {
    let mut encoder = Mp3Encoder::new(EncoderConfig {
        sample_rate: crate::session::RATE as u32,
        channels,
        bitrate: Bitrate::from_kbps(kbps)?,
    })?;
    encoder.enable_info_frame()?;
    let frame_size = 2 * u64::from(channels);
    if remaining == 0 || !remaining.is_multiple_of(frame_size) {
        return Err("Empty or truncated PCM recording".into());
    }
    let mut bytes = [0; 16384];
    let mut samples = Vec::with_capacity(bytes.len() / 2);
    let mut output = Vec::new();
    while remaining > 0 {
        let n = remaining.min(bytes.len() as u64) as usize;
        pcm.read_exact(&mut bytes[..n])?;
        remaining -= n as u64;
        samples.clear();
        samples.extend(
            bytes[..n]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b)),
        );
        output.clear();
        encoder.encode(&samples, &mut output)?;
        mp3.write_all(&output)?;
    }
    output.clear();
    encoder.flush(&mut output)?;
    mp3.write_all(&output)?;
    output.resize(encoder.info_frame_size(), 0);
    encoder.info_frame_into(&mut output)?;
    mp3.rewind()?;
    mp3.write_all(&output)?;
    mp3.flush()?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    Flac,
    Wav,
    Mp3,
    Opus,
}

impl Format {
    pub const ALL: [Self; 4] = [Self::Flac, Self::Wav, Self::Mp3, Self::Opus];
    pub fn ext(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
            Self::Opus => "opus",
        }
    }
    pub fn write(self, input: File, out: ExportFile<'_>, kbps: u16) -> Result<(), Error> {
        let len = input.metadata()?.len();
        if len == 0 || len % 4 != 0 {
            return Err("Missing or incomplete stereo frames".into());
        }
        self.write_frames(input, out, kbps, 0..len / 4)
    }
    pub fn write_frames(
        self,
        mut input: File,
        mut out: ExportFile<'_>,
        kbps: u16,
        frames: std::ops::Range<u64>,
    ) -> Result<(), Error> {
        if frames.is_empty() || frames.end > input.metadata()?.len() / 4 {
            return Err("Invalid PCM frame range".into());
        }
        let len = (frames.end - frames.start) * 4;
        input.seek(std::io::SeekFrom::Start(frames.start * 4))?;
        let mut input = input.take(len);
        match self {
            Self::Mp3 => mp3_encode(input, &mut out, 2, kbps, len)?,
            Self::Wav => {
                wave_header(&mut out, len)?;
                if std::io::copy(&mut input, &mut out)? != len {
                    return Err("Truncated PCM".into());
                }
            }
            Self::Flac => {
                let mut encoder = rusty_flac::Encoder::new(48000, 2, 16)?;
                out.write_all(&encoder.stream_info_placeholder().stream_header())?;
                let mut bytes = [0; 16384];
                let mut samples = Vec::with_capacity(8192);
                let mut remaining = len;
                while remaining > 0 {
                    let n = remaining.min(bytes.len() as u64) as usize;
                    input.read_exact(&mut bytes[..n])?;
                    samples.clear();
                    samples.extend(
                        bytes[..n]
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .map(|b| i16::from_le_bytes(*b) as i32),
                    );
                    encoder.push_interleaved(&samples)?;
                    for frame in encoder.take_frames() {
                        out.write_all(&frame.data)?;
                    }
                    remaining -= n as u64;
                }
                let (tail, info) = encoder.finish_frames();
                for frame in tail {
                    out.write_all(&frame.data)?;
                }
                out.seek(std::io::SeekFrom::Start(8))?;
                out.write_all(&info.to_bytes())?;
            }
            Self::Opus => {
                use opus_pure::{
                    Application, MAX_PACKET_BYTES, OggOpusWriter, OpusEncoder, OpusHead,
                };
                let mut encoder = OpusEncoder::new(48000, 2, Application::Audio)?;
                encoder.bitrate_bps = i32::from(kbps) * 1000;
                let head = OpusHead::for_encoder(&encoder, 48000);
                let end = len / 4 + u64::from(head.pre_skip);
                let mut writer = OggOpusWriter::new(&mut out, head)?;
                let mut packet = vec![0; MAX_PACKET_BYTES];
                let mut block = [0f32; 1920];
                let mut bytes = [0; 3840];
                let mut remaining = len;
                for i in 0..end.div_ceil(960) {
                    let n = remaining.min(3840) as usize;
                    input.read_exact(&mut bytes[..n])?;
                    bytes[n..].fill(0);
                    remaining -= n as u64;
                    for (sample, b) in block.iter_mut().zip(bytes.as_chunks::<2>().0) {
                        *sample = i16::from_le_bytes(*b) as f32 / 32768.;
                    }
                    let size = encoder.encode(&block, 960, &mut packet)?;
                    writer.write_packet_with_duration(
                        &packet[..size],
                        (end - i * 960).min(960) as u32,
                    )?;
                }
                writer.finish()?;
            }
        }
        out.file.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn riff_boundary_and_eight_hour_rf64_sizes() {
    let mut buf = vec![];
    wave_header(&mut buf, u32::MAX as u64 - 39).unwrap();
    assert_eq!(&buf[..4], b"RIFF");
    assert_eq!(buf.len(), 44);
    buf.clear();
    let frames = 48000u64 * 3600 * 8;
    wave_header(&mut buf, frames * 4).unwrap();
    assert_eq!(buf.len(), 80);
    assert_eq!(&buf[..4], b"RF64");
    assert_eq!(&buf[12..16], b"ds64");
    assert_eq!(&buf[20..28], &(frames * 4 + 72).to_le_bytes());
    assert_eq!(&buf[28..36], &(frames * 4).to_le_bytes());
    assert_eq!(&buf[36..44], &frames.to_le_bytes());
    assert_eq!(&buf[76..], &[255; 4]);
}
fn wave_header(out: &mut impl Write, len: u64) -> std::io::Result<()> {
    let large = len > u32::MAX as u64 - 36;
    if large {
        out.write_all(b"RF64\xff\xff\xff\xffWAVEds64")?;
        out.write_all(&28u32.to_le_bytes())?;
        for field in [len + 72, len, len / 4] {
            out.write_all(&field.to_le_bytes())?;
        }
        out.write_all(&0u32.to_le_bytes())?;
    } else {
        out.write_all(b"RIFF")?;
        out.write_all(&(len as u32 + 36).to_le_bytes())?;
        out.write_all(b"WAVE")?;
    }
    out.write_all(b"fmt ")?;
    out.write_all(&16u32.to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&2u16.to_le_bytes())?;
    out.write_all(&48000u32.to_le_bytes())?;
    out.write_all(&192000u32.to_le_bytes())?;
    out.write_all(&4u16.to_le_bytes())?;
    out.write_all(&16u16.to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(
        &u32::try_from(if large { u32::MAX as u64 } else { len })
            .unwrap()
            .to_le_bytes(),
    )
}
