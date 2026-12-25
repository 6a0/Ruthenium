//! Where the mixer's output goes: the sound card (through cpal, with the `device`
//! feature), or a WAV file paced in real time. The device is behind this seam so that
//! everything else builds and tests with no sound card or system library.
//!
//! The device's thread opens the default output, gives the engine a new mixer for it,
//! and watches it: when the stream fails or the system's default output changes, the
//! sounds stop and it opens again (vanilla reloads its sound engine then). When nothing
//! opens, the game runs silent, says so once, and tries again every few seconds.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::engine::Engine;
use crate::mixer::Mixer;
use crate::spatial::ListenerCell;
use crate::wav::WavWriter;

/// Where sound goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// The system's default output device.
    Device,
    /// A WAV file, written in real time, in place of the device.
    Wav(PathBuf),
}

/// The WAV file's rate.
pub const WAV_RATE: u32 = 48_000;

pub(crate) fn spawn(
    output: Output,
    engine: Arc<Mutex<Engine>>,
    listener: Arc<ListenerCell>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("sound-output".into())
        .spawn(move || match output {
            Output::Wav(path) => wav(&path, &engine, listener, &stop),
            Output::Device => device(&engine, &listener, &stop),
        })
}

fn lock(engine: &Mutex<Engine>) -> std::sync::MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Renders at `WAV_RATE` as time passes and writes it to `path`.
fn wav(
    path: &std::path::Path,
    engine: &Mutex<Engine>,
    listener: Arc<ListenerCell>,
    stop: &AtomicBool,
) {
    let mut file = match WavWriter::create(path, WAV_RATE) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[sound] {}: {e}; the game is silent", path.display());
            return;
        }
    };
    let (mut mixer, link) = Mixer::new(WAV_RATE, listener);
    lock(engine).attach(link);
    eprintln!("[sound] output: {} at {WAV_RATE} Hz", path.display());
    let started = Instant::now();
    let mut written: u64 = 0;
    let mut block = vec![0.0f32; 2 * 4096];
    let mut last_flush = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let due = (started.elapsed().as_secs_f64() * f64::from(WAV_RATE)) as u64;
        while written < due {
            let n = ((due - written) as usize).min(block.len() / 2);
            mixer.render(&mut block[..2 * n]);
            if let Err(e) = file.write(&block[..2 * n]) {
                eprintln!("[sound] {}: {e}", path.display());
                lock(engine).detach();
                return;
            }
            written += n as u64;
        }
        if last_flush.elapsed() > Duration::from_secs(1) {
            let _ = file.flush(WAV_RATE);
            last_flush = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = file.flush(WAV_RATE);
    lock(engine).detach();
}

#[cfg(not(feature = "device"))]
fn device(_engine: &Mutex<Engine>, _listener: &Arc<ListenerCell>, _stop: &AtomicBool) {
    eprintln!("[sound] built without a sound device: the game is silent");
}

/// How long to wait before opening an output again that opened and then failed: not at all
/// after one that worked for a while (headphones pulled out: the sounds go on through the
/// speakers), longer each time after one that keeps failing at once.
#[cfg(any(feature = "device", test))]
#[derive(Debug, Default)]
struct Reopen {
    wait: Duration,
}

#[cfg(any(feature = "device", test))]
impl Reopen {
    const FIRST: Duration = Duration::from_millis(250);
    const MOST: Duration = Duration::from_secs(5);
    /// An output that lasted this long worked.
    const WORKED: Duration = Duration::from_secs(10);

    fn after(&mut self, lasted: Duration) -> Duration {
        self.wait = if lasted >= Self::WORKED {
            Duration::ZERO
        } else {
            (self.wait * 2).clamp(Self::FIRST, Self::MOST)
        };
        self.wait
    }

    /// It has failed so often that the log need not hear of it each time.
    fn hopeless(&self) -> bool {
        self.wait >= Self::MOST
    }
}

/// Waits, unless asked to stop: then it says so by `false`.
#[cfg(feature = "device")]
fn pause(time: Duration, stop: &AtomicBool) -> bool {
    let until = Instant::now() + time;
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

#[cfg(feature = "device")]
fn device(engine: &Mutex<Engine>, listener: &Arc<ListenerCell>, stop: &AtomicBool) {
    let mut said = false;
    let mut reopen = Reopen::default();
    while !stop.load(Ordering::Acquire) {
        match cpal_out::open(engine, listener) {
            Ok(open) => {
                said = false;
                if !reopen.hopeless() {
                    eprintln!("[sound] output: {}", open.describe());
                }
                let opened = Instant::now();
                let mut wait = Duration::ZERO;
                let mut checked = opened;
                let mut ran_dry: Option<Instant> = None;
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(100));
                    if open.failed() {
                        let quiet = reopen.hopeless();
                        wait = reopen.after(opened.elapsed());
                        if !quiet {
                            eprintln!(
                                "[sound] the output device went away{}",
                                if reopen.hopeless() {
                                    "; it keeps failing: tried again every few seconds"
                                } else {
                                    ""
                                }
                            );
                        }
                        break;
                    }
                    if checked.elapsed() > Duration::from_secs(2) {
                        checked = Instant::now();
                        // (The sound goes on after one, with a click at most.)
                        if ran_dry.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                            let times = open.take_underruns();
                            if times > 0 {
                                ran_dry = Some(checked);
                                eprintln!("[sound] the output ran dry {times} times");
                            }
                        }
                        if open.default_changed() {
                            eprintln!("[sound] the system's default output changed");
                            break;
                        }
                    }
                }
                lock(engine).detach();
                drop(open);
                if !pause(wait, stop) {
                    return;
                }
            }
            Err(e) => {
                if !said {
                    eprintln!("[sound] no output device ({e}): the game is silent");
                    said = true;
                }
                // Try again in a while, unless asked to stop.
                if !pause(Duration::from_secs(3), stop) {
                    return;
                }
            }
        }
    }
}

#[cfg(feature = "device")]
mod cpal_out {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{BufferSize, FromSample, SampleFormat, SizedSample, StreamConfig};

    use super::lock;
    use crate::engine::Engine;
    use crate::mixer::Mixer;
    use crate::spatial::ListenerCell;

    /// Frames asked for per callback: 5.3 ms at 48 kHz (the device's own size if refused).
    const BUFFER: u32 = 256;
    /// The most frames rendered at once; larger callbacks are filled in pieces.
    const CHUNK: usize = 4096;

    /// What a stream's error callback has seen.
    #[derive(Debug, Default)]
    pub(super) struct Health {
        failed: AtomicBool,
        underruns: AtomicU32,
    }

    impl Health {
        /// Notes an error. Some are only news, and the stream plays on: it moved to
        /// another device with the system, it ran dry for a moment (a busy computer), or
        /// its thread got no priority.
        pub(super) fn note(&self, kind: cpal::ErrorKind) {
            match kind {
                cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => {}
                cpal::ErrorKind::Xrun => {
                    self.underruns.fetch_add(1, Ordering::Relaxed);
                }
                _ => self.failed.store(true, Ordering::Release),
            }
        }
    }

    pub(super) struct Open {
        _stream: cpal::Stream,
        health: Arc<Health>,
        name: String,
        rate: u32,
        channels: u16,
        buffer: BufferSize,
        format: SampleFormat,
    }

    impl Open {
        pub(super) fn describe(&self) -> String {
            let buffer = match self.buffer {
                BufferSize::Fixed(n) => format!("{n} frames"),
                BufferSize::Default => "the device's buffer".into(),
            };
            format!(
                "{}, {} Hz, {} channels, {:?}, {buffer}",
                self.name, self.rate, self.channels, self.format
            )
        }

        pub(super) fn failed(&self) -> bool {
            self.health.failed.load(Ordering::Acquire)
        }

        /// How often it ran dry since this was last asked.
        pub(super) fn take_underruns(&self) -> u32 {
            self.health.underruns.swap(0, Ordering::Relaxed)
        }

        pub(super) fn default_changed(&self) -> bool {
            name(cpal::default_host().default_output_device().as_ref()) != self.name
        }
    }

    fn name(d: Option<&cpal::Device>) -> String {
        d.and_then(|d| d.description().ok())
            .map_or_else(|| "(none)".into(), |d| d.name().to_owned())
    }

    pub(super) fn open(
        engine: &Mutex<Engine>,
        listener: &Arc<ListenerCell>,
    ) -> Result<Open, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no default output")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let channels = supported.channels();
        let rate = supported.sample_rate();
        let health = Arc::new(Health::default());
        let mut last = String::new();
        for buffer in [BufferSize::Fixed(BUFFER), BufferSize::Default] {
            let config = StreamConfig {
                channels,
                sample_rate: rate,
                buffer_size: buffer,
            };
            let (mixer, link) = Mixer::new(rate, listener.clone());
            let built = match format {
                SampleFormat::F32 => build::<f32>(&device, &config, mixer, &health),
                SampleFormat::I16 => build::<i16>(&device, &config, mixer, &health),
                SampleFormat::U16 => build::<u16>(&device, &config, mixer, &health),
                SampleFormat::I32 => build::<i32>(&device, &config, mixer, &health),
                SampleFormat::F64 => build::<f64>(&device, &config, mixer, &health),
                other => return Err(format!("unsupported sample format {other:?}")),
            };
            match built.and_then(|s| s.play().map(|()| s).map_err(|e| e.to_string())) {
                Ok(stream) => {
                    lock(engine).attach(link);
                    return Ok(Open {
                        _stream: stream,
                        health,
                        name: name(Some(&device)),
                        rate,
                        channels,
                        buffer,
                        format,
                    });
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn build<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        config: &StreamConfig,
        mut mixer: Mixer,
        health: &Arc<Health>,
    ) -> Result<cpal::Stream, String> {
        let channels = usize::from(config.channels.max(1));
        let mut scratch = vec![0.0f32; 2 * CHUNK];
        let health = health.clone();
        device
            .build_output_stream::<T, _, _>(
                *config,
                move |out: &mut [T], _| {
                    for piece in out.chunks_mut(CHUNK * channels) {
                        let frames = piece.len() / channels;
                        let mixed = &mut scratch[..2 * frames];
                        mixer.render(mixed);
                        for (f, frame) in piece.chunks_mut(channels).enumerate() {
                            let (l, r) = (mixed[2 * f], mixed[2 * f + 1]);
                            if channels == 1 {
                                frame[0] = T::from_sample((l + r) * 0.5);
                                continue;
                            }
                            for (c, s) in frame.iter_mut().enumerate() {
                                *s = T::from_sample(match c {
                                    0 => l,
                                    1 => r,
                                    _ => 0.0,
                                });
                            }
                        }
                    }
                },
                move |e| health.note(e.kind()),
                None,
            )
            .map_err(|e| e.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// An output that runs dry for a moment plays on; one that is gone is opened
        /// again, which stops every sound.
        #[test]
        fn only_an_output_that_is_gone_has_failed() {
            use cpal::ErrorKind;
            let h = Health::default();
            for kind in [
                ErrorKind::Xrun,
                ErrorKind::RealtimeDenied,
                ErrorKind::DeviceChanged,
                ErrorKind::Xrun,
            ] {
                h.note(kind);
                assert!(!h.failed.load(Ordering::Acquire), "{kind:?}");
            }
            assert_eq!(h.underruns.load(Ordering::Relaxed), 2);
            for kind in [ErrorKind::DeviceNotAvailable, ErrorKind::StreamInvalidated] {
                let h = Health::default();
                h.note(kind);
                assert!(h.failed.load(Ordering::Acquire), "{kind:?}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An output that opens and fails at once is not opened again in a tight loop (a
    /// player's headless machine did so 8 times a second), one that worked is at once.
    #[test]
    fn an_output_that_keeps_failing_is_opened_ever_less_often() {
        let ms = Duration::from_millis;
        let mut r = Reopen::default();
        let waits: Vec<Duration> = (0..7).map(|_| r.after(ms(100))).collect();
        assert_eq!(waits, [250, 500, 1000, 2000, 4000, 5000, 5000].map(ms));
        assert!(r.hopeless());
        assert_eq!(r.after(Duration::from_secs(60)), Duration::ZERO);
        assert!(!r.hopeless());
        assert_eq!(r.after(ms(100)), ms(250));
    }
}
