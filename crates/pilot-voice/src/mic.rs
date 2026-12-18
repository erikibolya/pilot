//! Microphone capture into 16 kHz mono PCM16 samples.

#[cfg(windows)]
mod imp {
    use std::mem::size_of;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use windows_sys::Win32::Media::Audio::{
        waveInAddBuffer, waveInClose, waveInGetErrorTextW, waveInGetNumDevs, waveInOpen,
        waveInPrepareHeader, waveInReset, waveInStart, waveInStop, waveInUnprepareHeader,
        CALLBACK_NULL, HWAVEIN, WAVEFORMATEX, WAVEHDR, WAVERR_STILLPLAYING, WAVE_FORMAT_PCM,
        WAVE_MAPPER, WHDR_DONE, WHDR_PREPARED,
    };
    use windows_sys::Win32::Media::{
        MMSYSERR_ALLOCATED, MMSYSERR_BADDEVICEID, MMSYSERR_NODRIVER, MMSYSERR_NOERROR,
    };

    use crate::wav::SAMPLE_RATE;
    use crate::VoiceError;

    const CHANNELS: u16 = 1;
    const BITS_PER_SAMPLE: u16 = 16;
    const SAMPLE_BYTES: usize = (BITS_PER_SAMPLE / 8) as usize;
    const BLOCK_ALIGN: u16 = CHANNELS * (BITS_PER_SAMPLE / 8);
    /// Number of rotating capture buffers; 4 × 100 ms tolerates scheduler hiccups.
    const BUFFER_COUNT: usize = 4;
    const BUFFER_MS: usize = 100;
    const SAMPLES_PER_BUFFER: usize = (SAMPLE_RATE as usize * BUFFER_MS) / 1000;
    const POLL_INTERVAL: Duration = Duration::from_millis(5);

    struct Shared {
        samples: Mutex<Vec<i16>>,
        stop: AtomicBool,
    }

    /// One prepared `WAVEHDR` plus the stable sample storage it points at.
    struct Buffer {
        hdr: Box<WAVEHDR>,
        data: Box<[i16]>,
        prepared: bool,
        queued: bool,
    }

    impl Buffer {
        fn new(sample_count: usize) -> Self {
            let data = vec![0i16; sample_count].into_boxed_slice();
            let hdr = Box::new(WAVEHDR {
                lpData: data.as_ptr() as *mut u8,
                dwBufferLength: (sample_count * SAMPLE_BYTES) as u32,
                ..Default::default()
            });
            Self {
                hdr,
                data,
                prepared: false,
                queued: false,
            }
        }

        fn hdr_ptr(&self) -> *const WAVEHDR {
            &*self.hdr as *const WAVEHDR
        }

        fn hdr_mut_ptr(&mut self) -> *mut WAVEHDR {
            &mut *self.hdr as *mut WAVEHDR
        }

        /// `WHDR_DONE` may be flipped by the winmm driver at any time, so read it with a
        /// volatile raw-pointer access (also avoids creating references to packed fields).
        fn is_done(&self) -> bool {
            let hdr = self.hdr_ptr();
            // SAFETY: `hdr` points to a live, properly aligned `WAVEHDR` owned by `self`.
            let flags = unsafe { ptr::addr_of!((*hdr).dwFlags).read_volatile() };
            flags & WHDR_DONE != 0
        }

        /// Copy the bytes recorded in the current cycle into `samples`.
        fn drain(&self, samples: &mut Vec<i16>) {
            let hdr = self.hdr_ptr();
            // SAFETY: same as `is_done`; dwBytesRecorded is only read while the buffer is done.
            let recorded =
                unsafe { ptr::addr_of!((*hdr).dwBytesRecorded).read_volatile() } as usize;
            let count = recorded.min(self.data.len() * SAMPLE_BYTES) / SAMPLE_BYTES;
            if count > 0 {
                samples.extend_from_slice(&self.data[..count]);
            }
        }
    }

    fn winmm_error_text(code: u32) -> String {
        let mut buffer = [0u16; 256];
        let result = unsafe { waveInGetErrorTextW(code, buffer.as_mut_ptr(), buffer.len() as u32) };
        if result == MMSYSERR_NOERROR {
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            let text = String::from_utf16_lossy(&buffer[..len]);
            if !text.is_empty() {
                return format!("{text} (kód {code})");
            }
        }
        format!("kód {code}")
    }

    fn open_error(code: u32) -> VoiceError {
        match code {
            MMSYSERR_BADDEVICEID | MMSYSERR_NODRIVER => VoiceError::MicUnavailable,
            MMSYSERR_ALLOCATED => VoiceError::MicStart(format!(
                "mikrofon je už používaný jinou aplikací: {}",
                winmm_error_text(code)
            )),
            _ => VoiceError::MicStart(format!("waveInOpen selhal: {}", winmm_error_text(code))),
        }
    }

    fn check(rc: u32, what: &str) -> Result<(), String> {
        if rc == MMSYSERR_NOERROR {
            Ok(())
        } else {
            Err(format!("{what} selhal: {}", winmm_error_text(rc)))
        }
    }

    /// Owns the open `HWAVEIN` device and its buffers. Polled from the capture thread.
    struct Session {
        handle: HWAVEIN,
        buffers: Vec<Buffer>,
        started: bool,
    }

    // SAFETY: the `HWAVEIN` handle is opened with CALLBACK_NULL, so winmm never calls back into
    // this process and the handle can be used from any thread. `Session` owns the handle and its
    // buffers exclusively; it is moved from `MicRecorder::start` to the capture thread once, and
    // no other thread touches the device or the buffers until the capture thread has finished.
    unsafe impl Send for Session {}

    impl Session {
        fn open() -> Result<Self, VoiceError> {
            let device_count = unsafe { waveInGetNumDevs() };
            if device_count == 0 {
                return Err(VoiceError::MicUnavailable);
            }

            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: CHANNELS,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * u32::from(BLOCK_ALIGN),
                nBlockAlign: BLOCK_ALIGN,
                wBitsPerSample: BITS_PER_SAMPLE,
                cbSize: 0,
            };
            let mut handle: HWAVEIN = ptr::null_mut();
            let rc = unsafe { waveInOpen(&mut handle, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) };
            if rc != MMSYSERR_NOERROR {
                return Err(open_error(rc));
            }

            let mut session = Self {
                handle,
                buffers: (0..BUFFER_COUNT)
                    .map(|_| Buffer::new(SAMPLES_PER_BUFFER))
                    .collect(),
                started: false,
            };

            for index in 0..session.buffers.len() {
                let hdr = session.buffers[index].hdr_mut_ptr();
                let rc = unsafe {
                    waveInPrepareHeader(session.handle, hdr, size_of::<WAVEHDR>() as u32)
                };
                if let Err(message) = check(rc, "waveInPrepareHeader") {
                    let _ = session.finish(&mut Vec::new());
                    return Err(VoiceError::MicCapture(message));
                }
                session.buffers[index].prepared = true;
            }

            for index in 0..session.buffers.len() {
                let hdr = session.buffers[index].hdr_mut_ptr();
                let rc =
                    unsafe { waveInAddBuffer(session.handle, hdr, size_of::<WAVEHDR>() as u32) };
                if let Err(message) = check(rc, "waveInAddBuffer") {
                    let _ = session.finish(&mut Vec::new());
                    return Err(VoiceError::MicCapture(message));
                }
                session.buffers[index].queued = true;
            }

            let rc = unsafe { waveInStart(session.handle) };
            if let Err(message) = check(rc, "waveInStart") {
                let _ = session.finish(&mut Vec::new());
                return Err(VoiceError::MicCapture(message));
            }
            session.started = true;
            Ok(session)
        }

        /// Collect every finished buffer and immediately re-queue it for the next cycle.
        fn collect_and_requeue(&mut self, samples: &mut Vec<i16>) -> Result<(), String> {
            for buf in &mut self.buffers {
                if !buf.is_done() {
                    continue;
                }
                buf.drain(samples);
                buf.queued = false;
                let hdr = buf.hdr_mut_ptr();
                // Clear WHDR_DONE before re-queuing so the same cycle is never collected twice.
                // SAFETY: `hdr` is a live WAVEHDR owned by `self`; the buffer is done and not
                // currently touched by the driver.
                unsafe {
                    ptr::addr_of_mut!((*hdr).dwFlags).write_volatile(WHDR_PREPARED);
                }
                let rc = unsafe { waveInAddBuffer(self.handle, hdr, size_of::<WAVEHDR>() as u32) };
                check(rc, "waveInAddBuffer")?;
                buf.queued = true;
            }
            Ok(())
        }

        /// Stop and reset the device, drain the final partial buffers, unprepare the headers
        /// and close the device. Best-effort: every step runs even if an earlier one failed.
        fn finish(mut self, samples: &mut Vec<i16>) -> Result<(), String> {
            if self.handle.is_null() {
                return Ok(());
            }
            let mut first_error: Option<String> = None;
            let mut record = |result: Result<(), String>| {
                if let Err(message) = result {
                    first_error.get_or_insert(message);
                }
            };

            if self.started {
                let rc = unsafe { waveInStop(self.handle) };
                record(check(rc, "waveInStop"));
                self.started = false;
            }
            let rc = unsafe { waveInReset(self.handle) };
            record(check(rc, "waveInReset"));

            // waveInReset marks all pending buffers as done; give the driver a short moment
            // to return them before unpreparing.
            let mut waited = 0;
            while self.buffers.iter().any(|b| b.queued && !b.is_done()) && waited < 40 {
                thread::sleep(POLL_INTERVAL);
                waited += 1;
            }
            for buf in &self.buffers {
                if buf.is_done() {
                    buf.drain(samples);
                }
            }

            for buf in &mut self.buffers {
                if !buf.prepared {
                    continue;
                }
                let hdr = buf.hdr_mut_ptr();
                let mut attempts = 0;
                loop {
                    let rc = unsafe {
                        waveInUnprepareHeader(self.handle, hdr, size_of::<WAVEHDR>() as u32)
                    };
                    if rc == MMSYSERR_NOERROR {
                        buf.prepared = false;
                        break;
                    }
                    if rc == WAVERR_STILLPLAYING && attempts < 20 {
                        attempts += 1;
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    }
                    record(check(rc, "waveInUnprepareHeader"));
                    break;
                }
            }

            let rc = unsafe { waveInClose(self.handle) };
            self.handle = ptr::null_mut();
            record(check(rc, "waveInClose"));

            match first_error {
                Some(message) => Err(message),
                None => Ok(()),
            }
        }
    }

    /// Cleans up the device if the capture thread cannot be spawned and its closure is dropped.
    struct SessionGuard(Option<Session>);

    impl SessionGuard {
        fn take(&mut self) -> Option<Session> {
            self.0.take()
        }
    }

    impl Drop for SessionGuard {
        fn drop(&mut self) {
            if let Some(session) = self.0.take() {
                let _ = session.finish(&mut Vec::new());
            }
        }
    }

    fn capture_loop(mut session: Session, shared: Arc<Shared>) -> Result<(), VoiceError> {
        let mut capture_error: Option<String> = None;
        loop {
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            let mut progressed = false;
            {
                // Lock only while appending finished buffers; never sleep while holding it.
                let mut samples = shared
                    .samples
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for buf in &mut session.buffers {
                    if buf.is_done() {
                        progressed = true;
                    }
                }
                if progressed {
                    if let Err(message) = session.collect_and_requeue(&mut samples) {
                        capture_error = Some(message);
                        break;
                    }
                }
            }
            if capture_error.is_some() {
                break;
            }
            if !progressed {
                thread::sleep(POLL_INTERVAL);
            }
        }

        // Final partial buffers are appended in order after everything collected above.
        let mut tail = Vec::new();
        let finish_result = session.finish(&mut tail);
        if !tail.is_empty() {
            let mut samples = shared
                .samples
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            samples.extend_from_slice(&tail);
        }
        if let Some(message) = capture_error {
            return Err(VoiceError::MicCapture(message));
        }
        finish_result.map_err(VoiceError::MicCapture)
    }

    /// Captures the default microphone (`WAVE_MAPPER`) as 16 kHz mono 16-bit PCM.
    pub struct MicRecorder {
        shared: Arc<Shared>,
        thread: Option<JoinHandle<Result<(), VoiceError>>>,
    }

    impl MicRecorder {
        /// Open the default microphone and start capturing into the background buffer.
        pub fn start() -> Result<Self, VoiceError> {
            let session = Session::open()?;
            let shared = Arc::new(Shared {
                samples: Mutex::new(Vec::new()),
                stop: AtomicBool::new(false),
            });
            let thread_shared = Arc::clone(&shared);
            let mut guard = SessionGuard(Some(session));
            let thread = thread::Builder::new()
                .name("pilot-mic".to_string())
                .spawn(move || {
                    let Some(session) = guard.take() else {
                        return Err(VoiceError::MicCapture(
                            "stav nahrávání z mikrofonu chybí".to_string(),
                        ));
                    };
                    capture_loop(session, thread_shared)
                })
                .map_err(|error| {
                    // On spawn failure the closure (and its guard) is dropped here, which
                    // closes the device before returning the error.
                    VoiceError::MicCapture(format!(
                        "nepodařilo se spustit vlákno pro nahrávání: {error}"
                    ))
                })?;
            Ok(Self {
                shared,
                thread: Some(thread),
            })
        }

        /// Stop capturing, release the microphone and return all collected samples.
        pub fn stop(mut self) -> Result<Vec<i16>, VoiceError> {
            self.shared.stop.store(true, Ordering::Release);
            let result = match self.thread.take() {
                Some(handle) => match handle.join() {
                    Ok(result) => result,
                    Err(_) => Err(VoiceError::MicCapture(
                        "vlákno nahrávání neočekávaně skončilo".to_string(),
                    )),
                },
                None => Ok(()),
            };
            let samples = std::mem::take(
                &mut *self
                    .shared
                    .samples
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            result.map(|()| samples)
        }

        /// Non-blocking snapshot of the samples captured so far.
        pub fn snapshot(&self) -> Vec<i16> {
            self.shared
                .samples
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }

        /// Duration in milliseconds of the samples captured so far.
        pub fn duration_ms(&self) -> u64 {
            let sample_count = self
                .shared
                .samples
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len() as u64;
            sample_count.saturating_mul(1000) / u64::from(SAMPLE_RATE)
        }
    }

    impl Drop for MicRecorder {
        fn drop(&mut self) {
            // Stops the capture thread and releases the device even when `stop` is not called.
            self.shared.stop.store(true, Ordering::Release);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::VoiceError;

    /// Non-Windows stub: microphone capture via winmm is Windows-only.
    pub struct MicRecorder {
        _private: (),
    }

    impl MicRecorder {
        pub fn start() -> Result<Self, VoiceError> {
            Err(VoiceError::MicUnavailable)
        }

        pub fn stop(self) -> Result<Vec<i16>, VoiceError> {
            Err(VoiceError::MicUnavailable)
        }

        pub fn snapshot(&self) -> Vec<i16> {
            Vec::new()
        }

        pub fn duration_ms(&self) -> u64 {
            0
        }
    }
}

pub use imp::MicRecorder;
