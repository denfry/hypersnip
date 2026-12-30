//! The snip sound (Settings › Play a sound when a snip is done): a short chime once a snip is copied or a GIF is saved (the user chose
//! it on 2026-12-23, in place of the shutter that played when the snip was taken: one sound per snip, at the end). `assets/
//! hypersnip-done.wav`, a soft two-note synth pluck made for hypersnip (mono 48 kHz, 1.15 s). Silent while Windows' sound scheme is
//! "No Sounds", as Windows' own sounds are.

use std::sync::Mutex;
use std::time::{Duration, Instant};

static WAV: &[u8] = include_bytes!("../../assets/hypersnip-done.wav");

/// When the chime that is playing ends. PlaySound plays inside this process, so a `--snip` process that quits at once (the snip handed
/// to HyperIsland, no notice of its own to wait for) cut it off after a few milliseconds every time: the process waits for this first.
static PLAYING_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

/// How much of the chime is still to play (zero when none is playing).
pub fn left() -> Duration {
    let until = *PLAYING_UNTIL.lock().unwrap_or_else(|p| p.into_inner());
    until.map_or(Duration::ZERO, |u| u.saturating_duration_since(Instant::now()))
}

/// Plays the chime, asynchronously. Silent in a scripted test run (`HYPERSNIP_TEST`) and under Windows' "No Sounds" scheme.
pub fn done() {
    #[cfg(debug_assertions)]
    if std::env::var_os("HYPERSNIP_TEST").is_some() {
        return;
    }
    #[cfg(windows)]
    if no_sounds_scheme() {
        return;
    }
    #[cfg(windows)]
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // (the length of the sound, and a little for the audio device to play out what it holds)
    let length = wav_length(WAV).unwrap_or(Duration::from_millis(1150)) + Duration::from_millis(150);
    *PLAYING_UNTIL.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now() + length);
    #[cfg(target_os = "linux")]
    crate::linux::sound::play(WAV);
    #[cfg(windows)]
    // SAFETY: SND_MEMORY reads the bytes of the static for as long as the sound plays; the static is never freed.
    unsafe {
        let _ = PlaySoundW(windows::core::PCWSTR(WAV.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Whether Control Panel › Sound › Sounds is set to the "No Sounds" scheme (`HKCU\AppEvents\Schemes`, default value `.None`).
#[cfg(windows)]
fn no_sounds_scheme() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the buffer and its length in bytes are handed over together.
    let ok = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("AppEvents\\Schemes"), None, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) }.is_ok();
    ok && is_none_scheme(&String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
}

/// How long a PCM WAV file plays: its `data` chunk over the byte rate of its `fmt ` chunk. Pure.
fn wav_length(wav: &[u8]) -> Option<Duration> {
    let u32_at = |i: usize| wav.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (mut at, mut byte_rate, mut data) = (12, None, None);
    while let (Some(id), Some(size)) = (wav.get(at..at + 4), u32_at(at + 4)) {
        match id {
            b"fmt " => byte_rate = u32_at(at + 16),
            b"data" => data = Some(size),
            _ => {}
        }
        // (chunks are padded to an even size)
        at += 8 + size as usize + (size as usize & 1);
    }
    let rate = byte_rate.filter(|r| *r > 0)?;
    Some(Duration::from_secs_f64(f64::from(data?) / f64::from(rate)))
}

/// The scheme name that means silence. Pure.
#[cfg(any(windows, test))]
fn is_none_scheme(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case(".None")
}

#[cfg(test)]
mod tests {
    use super::{WAV, is_none_scheme, wav_length};

    #[test]
    fn only_the_no_sounds_scheme_is_silent() {
        assert!(is_none_scheme(".None"));
        assert!(is_none_scheme(" .none "));
        assert!(!is_none_scheme(".Default"));
        assert!(!is_none_scheme(""));
    }

    #[test]
    fn the_chime_lasts_as_long_as_its_file_says() {
        // (mono 16-bit at 48 kHz, 55,200 frames)
        let length = wav_length(WAV).unwrap();
        assert!((length.as_secs_f64() - 1.15).abs() < 0.001, "{length:?}");
        assert_eq!(wav_length(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn the_chime_is_a_wav_file() {
        let wav = include_bytes!("../../assets/hypersnip-done.wav");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
    }
}
