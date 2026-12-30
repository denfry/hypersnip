//! libcanberra needs a seekable WAV. Keep the built-in chime in memory, even on a read-only install (#6357).
use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::FromRawFd;
use std::process::{Command, Stdio};

fn sound_file(wav: &[u8]) -> io::Result<File> {
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
    }
    // SAFETY: the name is a constant C string. A successful call gives us a new descriptor with close-on-exec.
    let fd = unsafe { memfd_create(c"hypersnip-done".as_ptr(), 1) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(wav)?;
    file.rewind()?;
    Ok(file)
}

pub fn play(wav: &'static [u8]) {
    std::thread::spawn(move || {
        let Ok(file) = sound_file(wav) else { return };
        let _ = Command::new("canberra-gtk-play").arg("--file=/dev/stdin")
            .stdin(file).stderr(Stdio::null()).status();
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_player_can_seek_back_to_the_start_of_the_chime() {
        use std::io::{Read, Seek};
        let mut f = super::sound_file(b"chime").unwrap();
        for _ in 0..2 {
            let mut buf = [0; 5];
            f.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"chime");
            f.rewind().unwrap();
        }
    }
}
