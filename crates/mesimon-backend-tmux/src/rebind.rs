//! Only a verified listener of this board may receive SIGUSR1. Acquire a
//! generation-bound handle *before* checking identity and keep it through send.
use super::{listener, tmux_bin};
use anyhow::{ensure, Context, Result};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(super) fn check(pid: i32, sock: &Path, conf: &Path, send: bool) -> Result<()> {
    ensure!(pid > 1, "invalid server PID");
    let handle = os::Handle::open(pid).context("obtain stable process identity")?;
    let (image, argv) = os::identity(pid)?;
    ensure!(image == tmux_bin().canonicalize()?, "different server executable");
    ensure!(matches_launch(&argv, sock, conf), "unrecognized private server launch");
    ensure!(listener::owners(sock)?.contains(&pid), "listener changed");
    if send {
        ensure!(
            matches!(sock.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "server name occupied"
        );
    }
    super::opening::check()?;
    handle.rebind(send).context("identity-bound server recovery")
}

fn matches_launch(args: &[Vec<u8>], sock: &Path, conf: &Path) -> bool {
    match args {
        [_, s, path, f, file, d] => {
            s == b"-S"
                && path == sock.as_os_str().as_bytes()
                && f == b"-f"
                && file == conf.as_os_str().as_bytes()
                && d == b"-D"
        }
        // On Linux setproctitle can replace the entire argument vector.
        // The verified executable and bound listening fd remain mandatory.
        #[cfg(target_os = "linux")]
        [title] => title == b"tmux: server" || title == b"mesimon-tmux: server",
        _ => false,
    }
}

#[cfg(target_os = "macos")]
mod os {
    use super::*;
    use std::ffi::OsStr;
    use std::path::PathBuf;
    type Token = [u32; 8];
    extern "C" {
        fn mesimon_token(pid: i32, token: *mut Token) -> i32;
        fn mesimon_rebind(token: *mut Token, send: i32) -> i32;
    }
    pub struct Handle(Token);
    impl Handle {
        pub fn open(pid: i32) -> Result<Self> {
            let mut t = [0; 8];
            // SAFETY: audit_token_t is eight 32-bit words.
            let rc = unsafe { mesimon_token(pid, &mut t) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc).into());
            }
            let uid = unsafe { libc::getuid() };
            ensure!(
                t[1] == uid && t[3] == uid && t[5] == pid as u32 && t[7] != 0,
                "foreign process"
            );
            Ok(Self(t))
        }
        pub fn rebind(mut self, send: bool) -> Result<()> {
            // SAFETY: pass the unmodified token obtained before inspection.
            let rc = unsafe { mesimon_rebind(&mut self.0, send.into()) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc).into());
            }
            Ok(())
        }
    }

    pub fn identity(pid: i32) -> Result<(PathBuf, Vec<Vec<u8>>)> {
        let mut buf = vec![0u8; 4096];
        // SAFETY: both calls receive writable buffers of their stated sizes.
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        ensure!(n > 0, "cannot inspect executable");
        let image = PathBuf::from(OsStr::from_bytes(&buf[..n as usize]));
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        buf.resize(1024 * 1024, 0);
        let mut len = buf.len();
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        ensure!(rc == 0 && len >= 4, "cannot inspect server arguments");
        let argc = u32::from_ne_bytes(buf[..4].try_into()?);
        ensure!(argc == 6, "unexpected server arguments");
        let mut words = buf[4..len].split(|c| *c == 0).skip(1).skip_while(|s| s.is_empty());
        let args = words.by_ref().take(argc as usize).map(<[u8]>::to_vec).collect();
        Ok((image, args))
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::PathBuf;
    pub struct Handle(OwnedFd);
    impl Handle {
        pub fn open(pid: i32) -> Result<Self> {
            // SAFETY: this creates a new owned descriptor or returns -1.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self(unsafe { OwnedFd::from_raw_fd(fd as i32) }))
        }
        pub fn rebind(self, send: bool) -> Result<()> {
            let sig = if send { libc::SIGUSR1 } else { 0 };
            // SAFETY: pidfd stays open and siginfo is optional.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.0.as_raw_fd(),
                    sig,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if rc < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }
    }

    pub fn identity(pid: i32) -> Result<(PathBuf, Vec<Vec<u8>>)> {
        let image = std::fs::read_link(format!("/proc/{pid}/exe"))?;
        let raw = std::fs::read(format!("/proc/{pid}/cmdline"))?;
        let mut argv: Vec<_> = raw.split(|&b| b == 0).map(<[u8]>::to_vec).collect();
        while argv.last().is_some_and(Vec::is_empty) {
            argv.pop();
        }
        Ok((image, argv))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_pairs_are_exact_bytes() {
        let sock = Path::new("/tmp/board/tmux.sock");
        let conf = Path::new("/state/board/tmux.conf");
        let mut argv = ["tmux", "-S", "/tmp/board/tmux.sock", "-f", "/state/board/tmux.conf", "-D"]
            .map(|s| s.as_bytes().to_vec());
        assert!(matches_launch(&argv, sock, conf));
        for i in 1..argv.len() {
            argv[i].push(b'x');
            assert!(!matches_launch(&argv, sock, conf));
            argv[i].pop();
        }
        assert!(!matches_launch(&argv[..5], sock, conf));
    }
}
