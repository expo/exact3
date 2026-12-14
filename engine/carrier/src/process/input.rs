use std::fs::File;
use std::io;

#[cfg(windows)]
pub(super) use miow::pipe::NamedPipe as Input;
#[cfg(unix)]
pub(super) use std::os::unix::net::UnixStream as Input;

#[cfg(unix)]
pub(super) fn pair() -> io::Result<(Input, File)> {
    let (writer, reader) = Input::pair()?;
    Ok((writer, std::os::fd::OwnedFd::from(reader).into()))
}

#[cfg(windows)]
pub(super) fn pair() -> io::Result<(Input, File)> {
    let nonce = getrandom::u64().map_err(io::Error::other)?;
    let name = format!(
        r"\\.\pipe\exact-carrier-{}-{nonce:016x}",
        std::process::id()
    );
    // Claim the only instance and connect our reader before spawning or writing any calls.
    let writer = miow::pipe::NamedPipeBuilder::new(&name)
        .first(true)
        .max_instances(1)
        .accept_remote(false)
        .inbound(false)
        .outbound(true)
        .create()?;
    let reader = File::open(name)?;
    writer.connect()?;
    Ok((writer, reader))
}

#[cfg(unix)]
pub(super) fn stop(input: &Input) {
    let _ = input.shutdown(std::net::Shutdown::Write);
}

#[cfg(windows)]
pub(super) fn stop(input: &Input) {
    let _ = input.disconnect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn stopping_input_releases_a_full_pipe_while_the_reader_stays_open() {
        let (input, mut reader) = pair().unwrap();
        let input = Arc::new(input);
        let writer = input.clone();
        let (done, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut writer = &*writer;
            let block = [1; 64 * 1024];
            let error = loop {
                if let Err(error) = writer.write_all(&block) {
                    break error;
                }
            };
            done.send(error).unwrap();
        });
        let mut first = [0];
        reader.read_exact(&mut first).unwrap();
        assert_eq!(first, [1]);
        stop(&input);
        result
            .recv_timeout(Duration::from_secs(5))
            .expect("writer stopped with its reader open");
        worker.join().unwrap();
    }
}
