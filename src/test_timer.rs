// macOS coalesces ordinary sleeps for background/SSH processes substantially.
// Use a one-shot kernel timer only for the short, explicitly requested feed test.
#[cfg(target_os = "macos")]
mod imp {
    use std::{
        io,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        time::Duration,
    };

    pub struct Timer(OwnedFd);

    impl Timer {
        pub fn new() -> io::Result<Self> {
            // SAFETY: kqueue has no pointers and transfers ownership of a valid fd on success.
            let fd = unsafe { libc::kqueue() };
            if fd == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
        }

        pub fn wait(&self, delay: Duration) -> io::Result<()> {
            let change = libc::kevent {
                ident: 1,
                filter: libc::EVFILT_TIMER,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: libc::NOTE_CRITICAL | libc::NOTE_NSECONDS,
                data: delay.as_nanos() as _, // caller's delay is at most 100 ms
                udata: std::ptr::null_mut(),
            };
            let mut event = std::mem::MaybeUninit::uninit();
            // SAFETY: both pointers reference one matching kevent; kqueue is owned by self.
            let received = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    &change,
                    1,
                    event.as_mut_ptr(),
                    1,
                    std::ptr::null(),
                )
            };
            if received == 1 {
                // SAFETY: a reported event initializes the one output slot passed above.
                let event = unsafe { event.assume_init() };
                if event.flags & libc::EV_ERROR != 0 {
                    return Err(io::Error::from_raw_os_error(event.data as i32));
                }
            } else if received == -1 {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
            Ok(())
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::{io, time::Duration};

    pub struct Timer;

    impl Timer {
        pub fn new() -> io::Result<Self> {
            Ok(Self)
        }

        pub fn wait(&self, delay: Duration) -> io::Result<()> {
            std::thread::sleep(delay);
            Ok(())
        }
    }
}

pub use imp::Timer;
