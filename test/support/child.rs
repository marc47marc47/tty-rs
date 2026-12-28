#![allow(dead_code)]
//! A child process as a ZMODEM line: its stdout is read, its stdin is written.
use serial_assistant_rust::zmodem_transfer::{Link, Progress};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel},
    thread,
    time::Duration,
};

/// The child's stdout is the incoming line, its stdin the outgoing line.
pub struct ChildLink {
    pub child: Child,
    input: Receiver<Vec<u8>>,
    output: ChildStdin,
    buffer: Vec<u8>,
}
impl ChildLink {
    pub fn spawn(program: &str, arguments: &[&str], directory: &Path) -> Self {
        let mut child = Command::new(program)
            .args(arguments)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot start {program}: {e}; is lrzsz installed?"));
        let mut stdout = child.stdout.take().unwrap();
        let output = child.stdin.take().unwrap();
        let (sender, input) = channel();
        thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(count) = stdout.read(&mut chunk) {
                if count == 0 || sender.send(chunk[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            output,
            buffer: vec![],
        }
    }
}
impl Link for ChildLink {
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if self.buffer.is_empty() {
            let received = if timeout.is_zero() {
                match self.input.try_recv() {
                    Ok(data) => Some(data),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
            } else {
                match self.input.recv_timeout(timeout) {
                    Ok(data) => Some(data),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
            };
            match received {
                Some(data) => self.buffer = data,
                None => return Ok(0),
            }
        }
        let count = buf.len().min(self.buffer.len());
        buf[..count].copy_from_slice(&self.buffer[..count]);
        self.buffer.drain(..count);
        Ok(count)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.output.write_all(data)?;
        self.output.flush()
    }
    fn cancelled(&self) -> bool {
        false
    }
    fn progress(&mut self, _: &Progress) {}
}
impl Drop for ChildLink {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
