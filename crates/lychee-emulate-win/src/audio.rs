//! Decode emulator sound clips and mix them into a 48 kHz stereo waveOut stream.
use std::{
    cell::UnsafeCell,
    collections::VecDeque,
    io::{Cursor, ErrorKind},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use symphonia::{
    core::{
        audio::SampleBuffer, codecs::Decoder, errors::Error, formats::FormatReader,
        io::MediaSourceStream, probe::Hint,
    },
    default::{get_codecs, get_probe},
};
use windows_sys::Win32::Media::Audio::*;

const RATE: u32 = 48_000;
const CLIP_SECONDS: u64 = 60;
const MAX_ENCODED_BYTES: usize = 64 * 1024 * 1024;
const MAX_VOICES: usize = 16;
const QUEUE_CAPACITY: usize = 64;
// A burst of Play requests leaves room to stop every active voice and reset the device.
const QUEUED_PLAYS: usize = QUEUE_CAPACITY - MAX_VOICES - 1;
const BUFFER_SAMPLES: usize = 960 * 2;
const POLL: Duration = Duration::from_millis(5);
const IDLE: Duration = Duration::from_millis(250);

/// Decode a complete sound effect into interleaved left and right samples.
pub fn decode_audio_to_stereo_48k(bytes: &[u8]) -> Result<Vec<f32>, String> {
    if bytes.len() > MAX_ENCODED_BYTES {
        return Err("encoded clip exceeds 64 MiB".into());
    }
    let mut clip = ClipDecoder::open(bytes.to_vec())?;
    while clip.decode_packet()? {}
    clip.finish()
}

// The RIFF reader uses the channel count, block size and rate in packet arithmetic
// during probing, before it exposes any codec parameters to the caller.
fn validate_wave(bytes: &[u8]) -> Result<(), String> {
    if bytes.get(8..12) != Some(b"WAVE") {
        return Err("invalid WAVE header".into());
    }
    let mut chunks = &bytes[12..];
    let mut block_size = 0;
    while let Some(header) = chunks.first_chunk::<8>() {
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let data = chunks.get(8..8 + len).ok_or("truncated WAVE chunk")?;
        match &header[..4] {
            b"fmt " => {
                let f = data.first_chunk::<16>().ok_or("truncated WAVE format")?;
                let tag = u16::from_le_bytes([f[0], f[1]]);
                let channels = u16::from_le_bytes([f[2], f[3]]);
                let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                block_size = u16::from_le_bytes([f[12], f[13]]) as usize;
                let bits = u16::from_le_bytes([f[14], f[15]]);
                if !matches!(tag, 1 | 3 | 6 | 7 | 0xfffe)
                    || !(1..=32).contains(&channels)
                    || rate == 0
                    || !matches!(bits, 8 | 16 | 24 | 32 | 64)
                    || block_size != usize::from(channels) * usize::from(bits / 8)
                {
                    return Err("unsupported WAVE format or invalid frame size".into());
                }
            }
            b"data" => {
                if block_size == 0 || !len.is_multiple_of(block_size) {
                    return Err("invalid WAVE data chunk".into());
                }
                return Ok(());
            }
            _ => {}
        }
        chunks = chunks.get(8 + len + (len & 1)..).unwrap_or_default();
    }
    Err("missing WAVE data chunk".into())
}

struct ClipDecoder {
    format: Box<dyn FormatReader>,
    codec: Box<dyn Decoder>,
    track_id: u32,
    scratch: Option<SampleBuffer<f32>>,
    samples: Vec<f32>,
    rate: u32,
    frames: u64,
    previous: [f32; 2],
    // Distance to the next output frame, in units of 1/RATE input frames.
    phase: u64,
}

impl ClipDecoder {
    fn open(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > MAX_ENCODED_BYTES {
            return Err("empty or oversized audio clip".into());
        }
        if bytes.starts_with(b"RIFF") {
            validate_wave(&bytes)?;
        }
        let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
        let format = get_probe()
            .format(
                &Hint::new(),
                source,
                &Default::default(),
                &Default::default(),
            )
            .map_err(|e| e.to_string())?
            .format;
        let track = format.default_track().ok_or("missing audio track")?;
        let params = &track.codec_params;
        if let (Some(frames), Some(rate)) = (params.n_frames, params.sample_rate)
            && frames > u64::from(rate) * CLIP_SECONDS
        {
            return Err("clip exceeds 60 seconds".into());
        }
        Ok(Self {
            codec: get_codecs()
                .make(params, &Default::default())
                .map_err(|e| e.to_string())?,
            track_id: track.id,
            format,
            scratch: None,
            samples: Vec::new(),
            rate: 0,
            frames: 0,
            previous: [0.0; 2],
            phase: u64::from(RATE),
        })
    }

    fn decode_packet(&mut self) -> Result<bool, String> {
        let packet = match self.format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != self.track_id {
            return Ok(true);
        }
        let decoded = self.codec.decode(&packet).map_err(|e| e.to_string())?;
        let spec = *decoded.spec();
        let channels = spec.channels.count();
        if channels == 0 || spec.rate == 0 || (self.rate != 0 && spec.rate != self.rate) {
            return Err("invalid or changing audio format".into());
        }
        self.rate = spec.rate;
        self.frames += decoded.frames() as u64;
        if self.frames > u64::from(self.rate) * CLIP_SECONDS {
            return Err("clip exceeds 60 seconds".into());
        }
        let frames = decoded.frames();
        let scratch = self
            .scratch
            .get_or_insert_with(|| SampleBuffer::new(frames as u64, spec));
        if scratch.capacity() < frames * channels {
            *scratch = SampleBuffer::new(frames as u64, spec);
        }
        scratch.copy_interleaved_ref(decoded);
        let input = scratch.samples();
        if self.rate == RATE && channels == 2 {
            self.samples.extend_from_slice(input);
            return Ok(true);
        }
        for frame in input.chunks_exact(channels) {
            let stereo = [frame[0], *frame.get(1).unwrap_or(&frame[0])];
            if self.rate == RATE {
                self.samples.extend(stereo);
            } else {
                while self.phase <= u64::from(RATE) {
                    let t = self.phase as f32 / RATE as f32;
                    for (left, right) in self.previous.into_iter().zip(stereo) {
                        self.samples.push(left * (1.0 - t) + right * t);
                    }
                    self.phase += u64::from(self.rate);
                }
                self.phase -= u64::from(RATE);
                self.previous = stereo;
            }
        }
        Ok(true)
    }

    fn finish(mut self) -> Result<Vec<f32>, String> {
        if self.samples.is_empty() {
            return Err("clip contains no audio frames".into());
        }
        // Hold the final frame through the remainder of its sample interval.
        while self.phase < u64::from(RATE) {
            self.samples.extend(self.previous);
            self.phase += u64::from(self.rate);
        }
        Ok(self.samples)
    }
}

struct Voice {
    handle: u32,
    samples: Vec<f32>,
    cursor: usize,
    gain: f32,
}

#[derive(Default)]
struct MixerState {
    voices: VecDeque<Voice>,
}

impl MixerState {
    fn play(&mut self, handle: u32, samples: Vec<f32>, gain: f32) {
        if samples.is_empty() || !gain.is_finite() {
            return;
        }
        if self.voices.len() == MAX_VOICES {
            self.voices.pop_front();
        }
        self.voices.push_back(Voice {
            handle,
            samples,
            cursor: 0,
            gain,
        });
    }

    fn stop(&mut self, handle: u32) {
        self.voices.retain(|voice| voice.handle != handle);
    }

    fn stop_all(&mut self) {
        self.voices.clear();
    }

    fn mix_into(&mut self, out_i16: &mut [i16]) -> bool {
        let rendered = !self.voices.is_empty() && !out_i16.is_empty();
        for block in out_i16.chunks_mut(BUFFER_SAMPLES) {
            let mut mix = [0.0f32; BUFFER_SAMPLES];
            self.voices.retain_mut(|voice| {
                let remaining = &voice.samples[voice.cursor..];
                let count = remaining.len().min(block.len());
                for (dst, sample) in mix.iter_mut().zip(&remaining[..count]) {
                    *dst += sample * voice.gain;
                }
                voice.cursor += count;
                voice.cursor < voice.samples.len()
            });
            for (dst, sum) in block.iter_mut().zip(mix) {
                // A smooth knee leaves quiet samples linear and approaches full scale at peaks.
                let magnitude = sum.abs();
                let limited = if magnitude > 0.875 {
                    (1.0 - 0.125 * 0.125 / (magnitude - 0.75)).copysign(sum)
                } else {
                    sum
                };
                *dst = (limited * 32768.0).round() as i16;
            }
        }
        rendered
    }
}

// WinMM retains both pointers until unprepare. The heap allocation never grows
// after prepare, and only the driver accesses queued sample storage.
#[repr(C, align(8))]
struct WaveBuffer {
    header: UnsafeCell<WAVEHDR>,
    samples: UnsafeCell<[i16; BUFFER_SAMPLES]>,
}

struct WaveOut {
    handle: HWAVEOUT,
    buffers: Vec<WaveBuffer>,
    prepared: usize,
    next: usize,
    last_write: Instant,
}

impl WaveOut {
    const HEADER_SIZE: u32 = size_of::<WAVEHDR>() as u32;

    fn open() -> Option<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = ptr::null_mut();
        // SAFETY: Both pointers are valid for the call; no callback or instance is registered.
        if unsafe { waveOutOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) } != 0 {
            return None;
        }
        let mut device = Self {
            handle,
            buffers: (0..3)
                .map(|_| WaveBuffer {
                    // SAFETY: The initial WAVEHDR consists entirely of nullable pointers and integers.
                    header: UnsafeCell::new(unsafe { std::mem::zeroed() }),
                    samples: UnsafeCell::new([0; BUFFER_SAMPLES]),
                })
                .collect(),
            prepared: 0,
            next: 0,
            last_write: Instant::now(),
        };
        for slot in &device.buffers {
            let header = slot.header.get();
            // SAFETY: The driver has not seen this slot yet. Both allocations are now stable.
            unsafe {
                (*header).lpData = slot.samples.get().cast();
                (*header).dwBufferLength = size_of::<[i16; BUFFER_SAMPLES]>() as u32;
            }
            // SAFETY: The initialized header and its PCM storage stay allocated through unprepare.
            if unsafe { waveOutPrepareHeader(handle, header, Self::HEADER_SIZE) } != 0 {
                return None;
            }
            device.prepared += 1;
        }
        Some(device)
    }

    fn fill(&mut self, mixer: &mut MixerState) -> bool {
        while !mixer.voices.is_empty() {
            let slot = &self.buffers[self.next];
            let header = slot.header.get();
            // SAFETY: dwFlags is DWORD-aligned within the aligned slot; WinMM updates it in place.
            let flags = unsafe { ptr::read_volatile(&raw const (*header).dwFlags) };
            if flags & (WHDR_INQUEUE | WHDR_DONE) == WHDR_INQUEUE {
                break;
            }
            // SAFETY: This buffer is new or returned by WinMM, so the mixer has exclusive access.
            mixer.mix_into(unsafe { &mut *slot.samples.get() });
            // SAFETY: This prepared, unqueued header still points to its original sample storage.
            if unsafe { waveOutWrite(self.handle, header, Self::HEADER_SIZE) } != 0 {
                return false;
            }
            self.last_write = Instant::now();
            self.next = (self.next + 1) % self.buffers.len();
        }
        true
    }
}

impl Drop for WaveOut {
    fn drop(&mut self) {
        // SAFETY: This thread owns the open handle. Reset returns outstanding buffers to us.
        unsafe { waveOutReset(self.handle) };
        let mut released = true;
        for slot in &self.buffers[..self.prepared] {
            // SAFETY: The successfully prepared headers and their buffers are still live.
            if unsafe { waveOutUnprepareHeader(self.handle, slot.header.get(), Self::HEADER_SIZE) }
                != 0
            {
                released = false;
            }
        }
        // SAFETY: All buffers remain allocated until after the device close attempt.
        unsafe { waveOutClose(self.handle) };
        if !released {
            // A failing driver may still own a pointer. Retain its small ring in that case.
            std::mem::forget(std::mem::take(&mut self.buffers));
        }
    }
}

struct Play {
    handle: u32,
    bytes: Vec<u8>,
    gain: f32,
}

enum Command {
    Play(Play),
    Stop(u32),
    StopAll,
    Shutdown,
}

/// Non-blocking UI handle. The worker owns the decoder, voices and waveOut device.
pub struct AudioEngine {
    tx: SyncSender<Command>,
    queued_plays: Arc<AtomicUsize>,
    active: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(QUEUE_CAPACITY);
        let queued_plays = Arc::new(AtomicUsize::new(0));
        let queued = Arc::clone(&queued_plays);
        let active = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let count = Arc::clone(&active);
        let quit = Arc::clone(&shutdown);
        let worker = thread::Builder::new()
            .name("lychee-audio-mixer".into())
            .spawn(move || run_mixer(rx, &queued, &count, &quit))
            .ok();
        Self {
            tx,
            queued_plays,
            active,
            shutdown,
            worker,
        }
    }

    pub fn play_bytes(&self, handle: u32, bytes: Vec<u8>, gain: f32) {
        if bytes.is_empty() || bytes.len() > MAX_ENCODED_BYTES || !gain.is_finite() {
            return;
        }
        if self.queued_plays.fetch_add(1, Ordering::Relaxed) >= QUEUED_PLAYS {
            self.queued_plays.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let play = Play {
            handle,
            bytes,
            gain,
        };
        if self.tx.try_send(Command::Play(play)).is_err() {
            self.queued_plays.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub fn stop(&self, handle: u32) {
        let _ = self.tx.try_send(Command::Stop(handle));
    }

    pub fn stop_all(&self) {
        let _ = self.tx.try_send(Command::StopAll);
    }

    pub fn active_voices(&self) -> usize {
        self.active.load(Ordering::Relaxed)
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        // The flag handles a full queue, the message wakes a thread blocked on an empty one.
        self.shutdown.store(true, Ordering::Release);
        let _ = self.tx.try_send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run_mixer(
    rx: Receiver<Command>,
    queued_plays: &AtomicUsize,
    active: &AtomicUsize,
    shutdown: &AtomicBool,
) {
    let mut mixer = MixerState::default();
    let mut device: Option<WaveOut> = None;
    let mut pending = VecDeque::<Play>::new();
    let mut loading: Option<(u32, f32, ClipDecoder)> = None;
    let mut next_poll = Instant::now();
    while !shutdown.load(Ordering::Acquire) {
        if loading.is_none()
            && let Some(play) = pending.pop_front()
        {
            loading = ClipDecoder::open(play.bytes)
                .ok()
                .map(|clip| (play.handle, play.gain, clip));
        }
        if let Some((_, _, clip)) = &mut loading {
            match clip.decode_packet() {
                Ok(true) => {}
                Ok(false) => {
                    if let Some((handle, gain, clip)) = loading.take()
                        && let Ok(samples) = clip.finish()
                    {
                        mixer.play(handle, samples, gain);
                    }
                }
                Err(_) => loading = None,
            }
        }

        let now = Instant::now();
        if !mixer.voices.is_empty() && now >= next_poll {
            if device.is_none() {
                device = WaveOut::open();
            }
            if !device.as_mut().is_some_and(|out| out.fill(&mut mixer)) {
                mixer.stop_all();
                device = None;
            }
            next_poll = now + POLL;
        }
        if mixer.voices.is_empty()
            && device
                .as_ref()
                .is_some_and(|out| out.last_write.elapsed() >= IDLE)
        {
            device = None;
        }
        active.store(mixer.voices.len(), Ordering::Relaxed);
        let command = if loading.is_some() || !pending.is_empty() {
            rx.try_recv().ok()
        } else if !mixer.voices.is_empty() {
            rx.recv_timeout(next_poll.saturating_duration_since(Instant::now()))
                .ok()
        } else if let Some(out) = &device {
            rx.recv_timeout(IDLE.saturating_sub(out.last_write.elapsed()))
                .ok()
        } else {
            rx.recv().ok()
        };
        match command {
            Some(Command::Play(play)) => {
                queued_plays.fetch_sub(1, Ordering::Relaxed);
                if pending.len() == MAX_VOICES {
                    pending.pop_front();
                }
                pending.push_back(play);
            }
            Some(Command::Stop(handle)) => {
                pending.retain(|p| p.handle != handle);
                loading.take_if(|(h, _, _)| *h == handle);
                mixer.stop(handle);
            }
            Some(Command::StopAll) => {
                pending.clear();
                loading = None;
                mixer.stop_all();
                device = None;
            }
            Some(Command::Shutdown) => break,
            None => {}
        }
    }
    active.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let len = std::mem::size_of_val(samples) as u32;
        let mut bytes = Vec::with_capacity(44 + len as usize);
        bytes.extend(b"RIFF");
        bytes.extend((36 + len).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend((channels * 2).to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(len.to_le_bytes());
        bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        bytes
    }

    #[test]
    fn mono_24k_sine_interpolates_across_packets_and_duplicates_both_channels() {
        let source: Vec<i16> = (0..2400)
            .map(|i| {
                (12_000.0 * (std::f32::consts::TAU * 440.0 * i as f32 / 24_000.0).sin()) as i16
            })
            .collect();
        let decoded = decode_audio_to_stereo_48k(&wav(24_000, 1, &source)).unwrap();
        assert_eq!(decoded.len(), source.len() * 4);
        for (i, pair) in decoded.as_chunks::<2>().0.iter().enumerate() {
            let a = f32::from(source[i / 2]);
            let b = f32::from(source[i.div_ceil(2).min(source.len() - 1)]);
            assert!((pair[0] - (a + b) / 65536.0).abs() < 1e-6);
            assert_eq!(pair[0], pair[1]);
        }
    }

    #[test]
    fn stereo_48k_keeps_channel_order_and_samples() {
        let source: Vec<_> = (0..2400)
            .flat_map(|i| {
                let theta = std::f32::consts::TAU * 880.0 * i as f32 / RATE as f32;
                [
                    (20_000.0 * theta.sin()) as i16,
                    (8000.0 * theta.cos()) as i16,
                ]
            })
            .collect();
        let decoded = decode_audio_to_stereo_48k(&wav(RATE, 2, &source)).unwrap();
        assert_eq!(decoded.len(), source.len());
        for (actual, pcm) in decoded.into_iter().zip(source) {
            assert_eq!(actual, f32::from(pcm) / 32768.0);
        }
    }

    #[test]
    fn downsampling_keeps_fractional_phase_and_first_two_channels() {
        let source: Vec<_> = (0..4000i16).flat_map(|n| [n, -n, 9000]).collect();
        let decoded = decode_audio_to_stereo_48k(&wav(88_200, 3, &source)).unwrap();
        assert_eq!(decoded.len(), (4000usize * 48_000).div_ceil(88_200) * 2);
        for (i, pair) in decoded.as_chunks::<2>().0.iter().enumerate() {
            let expected = (i as f32 * 88_200.0 / 48_000.0).min(3999.0) / 32768.0;
            assert!((pair[0] - expected).abs() < 1e-6);
            assert!((pair[1] + expected).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_empty_corrupt_truncated_and_oversized_clips() {
        for bytes in [&[][..], b"not an audio file", b"OggS"] {
            assert!(decode_audio_to_stereo_48k(bytes).is_err());
        }
        let valid = wav(RATE, 1, &[900; 2000]);
        assert!(decode_audio_to_stereo_48k(&valid[..valid.len() - 2]).is_err());
        let mut bad_rate = valid.clone();
        bad_rate[24..28].fill(0);
        assert!(decode_audio_to_stereo_48k(&bad_rate).is_err());
        let mut bad_frame = valid;
        bad_frame[32..34].fill(0);
        assert!(decode_audio_to_stereo_48k(&bad_frame).is_err());
        assert!(decode_audio_to_stereo_48k(&wav(10, 1, &[0; 601])).is_err());
    }

    #[test]
    fn voices_mix_at_their_gains_and_stop_independently() {
        let mut mixer = MixerState::default();
        mixer.play(10, [0.5, -0.25].repeat(3), 0.5);
        mixer.play(20, [0.25, -0.5].repeat(3), 0.5);
        let mut frame = [0; 2];
        assert!(mixer.mix_into(&mut frame));
        assert_eq!(frame, [12288, -12288]);
        mixer.stop(10);
        assert!(mixer.mix_into(&mut frame));
        assert_eq!(frame, [4096, -8192]);
        let mut tail = [123; 4];
        assert!(mixer.mix_into(&mut tail));
        assert_eq!(tail, [4096, -8192, 0, 0]);
        assert!(!mixer.mix_into(&mut frame));
        assert_eq!(frame, [0, 0]);
    }

    #[test]
    fn overlapping_peaks_soft_clip_monotonically_in_both_channels() {
        let mut mixer = MixerState::default();
        for handle in [1, 2] {
            mixer.play(handle, vec![0.5, -0.5, 1.0, -1.0], 1.0);
        }
        let mut samples = [0; 4];
        assert!(mixer.mix_into(&mut samples));
        assert!(samples[0] > 28_672 && samples[2] > samples[0]);
        assert!(samples[2] < i16::MAX);
        assert_eq!(samples[1], -samples[0]);
        assert_eq!(samples[3], -samples[2]);
    }

    #[test]
    fn seventeenth_voice_evicts_oldest_and_stop_all_silences_the_rest() {
        let mut mixer = MixerState::default();
        mixer.play(0, vec![0.5; 4], 1.0);
        for handle in 1..=MAX_VOICES as u32 {
            mixer.play(handle, vec![1.0 / 64.0; 4], 1.0);
        }
        let mut frame = [0; 2];
        assert!(mixer.mix_into(&mut frame));
        assert_eq!(frame, [8192; 2]);
        mixer.stop_all();
        assert!(!mixer.mix_into(&mut frame));
        assert_eq!(frame, [0; 2]);
    }

    #[test]
    fn engine_accepts_play_and_stop_and_joins_under_a_command_flood() {
        let bytes = wav(RATE, 1, &[0; 9600]);
        let flood = wav(RATE, 1, &[0; 8]);
        let started = Instant::now();
        let engine = AudioEngine::new();
        assert_eq!(engine.active_voices(), 0);
        engine.play_bytes(1, bytes, 1.0);
        thread::sleep(Duration::from_millis(30));
        engine.stop(1);
        for handle in 2..512 {
            engine.play_bytes(handle, flood.clone(), 1.0);
            engine.stop(handle);
        }
        engine.stop_all();
        drop(engine);
        assert!(started.elapsed() < Duration::from_millis(500));
    }
}
