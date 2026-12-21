//! Closing the cancellation pipe wakes both PTY directions even if a descendant
//! has inherited the slave and neither consumes input nor produces output.

use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;

use filedescriptor::{FileDescriptor, POLLIN, POLLOUT, Pipe, poll, pollfd};
use portable_pty::MasterPty;

pub(super) struct Stream {
    fd: FileDescriptor,
    cancel: Arc<FileDescriptor>,
}

pub(super) fn open(master: &dyn MasterPty) -> Result<(Stream, Stream, FileDescriptor), String> {
    let fd = master.as_raw_fd().ok_or("Missing terminal descriptor")?;
    let mut fd = FileDescriptor::dup(&fd).map_err(|e| e.to_string())?;
    fd.set_non_blocking(true).map_err(|e| e.to_string())?;
    let pipe = Pipe::new().map_err(|e| e.to_string())?;
    let cancel = Arc::new(pipe.read);
    let writer = Stream {
        fd: fd.try_clone().map_err(|e| e.to_string())?,
        cancel: cancel.clone(),
    };
    Ok((Stream { fd, cancel }, writer, pipe.write))
}

impl Stream {
    fn wait(&self, events: i16) -> io::Result<()> {
        let mut fds = [
            pollfd {
                fd: self.fd.as_raw_fd(),
                events,
                revents: 0,
            },
            pollfd {
                fd: self.cancel.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            },
        ];
        match poll(&mut fds, None) {
            Ok(_) if fds[1].revents != 0 => Err(ErrorKind::BrokenPipe.into()),
            Ok(_) => Ok(()),
            Err(filedescriptor::Error::Poll(e)) => Err(e),
            Err(e) => Err(io::Error::other(e)),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.fd.read(buf) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.wait(POLLIN)?,
                result => return result,
            }
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            match self.fd.write(buf) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.wait(POLLOUT)?,
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.fd.flush()
    }
}
