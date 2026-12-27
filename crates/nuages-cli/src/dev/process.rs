//! Give each build or server its own group. A terminal interrupt belongs
//! to the supervisor, which stops only the work it actually started.
use rustix::{
    io::Errno,
    process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid},
};
use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, Command, ExitStatus, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};

pub(super) struct Group {
    child: Child,
    id: Pid,
    reaped: bool,
}

impl Group {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        let child = command.stdin(Stdio::null()).process_group(0).spawn()?;
        let id = Pid::from_child(&child);
        Ok(Self {
            child,
            id,
            reaped: false,
        })
    }

    fn signal(&self, signal: Signal) -> io::Result<()> {
        if !self.reaped {
            match kill_process_group(self.id, signal) {
                Ok(()) | Err(Errno::SRCH) => (),
                // Darwin can return EPERM when the group has no live
                // members but its exited leader is still waitable. Never
                // suppress a permission failure for a running supervisor.
                #[cfg(target_os = "macos")]
                Err(Errno::PERM) if self.exited()? => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    // Leave the group's leader waitable until all surviving children have
    // been signalled. Its process-group ID cannot be reused in the meantime.
    fn exited(&self) -> io::Result<bool> {
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        loop {
            match waitid(WaitId::Pid(self.id), options) {
                Ok(status) => return Ok(status.is_some()),
                Err(Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        if !self.exited()? {
            return Ok(None);
        }
        self.signal(Signal::KILL)?;
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(Some(status))
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.poll()? {
                return Ok(status);
            }
            sleep(Duration::from_millis(40)).await;
        }
    }

    pub async fn stop(mut self) -> io::Result<()> {
        self.signal(Signal::TERM)?;
        if let Ok(status) = timeout(Duration::from_secs(3), self.wait()).await {
            status?;
        } else {
            eprintln!("nuages dev: server did not stop within 3 seconds, forcing shutdown");
            self.signal(Signal::KILL)?;
            self.child.wait()?;
            self.reaped = true;
        }
        Ok(())
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // Includes SIGINT/SIGTERM while Cargo is still compiling and errors
        // during server replacement. Never leave the build or listener behind.
        if !self.reaped {
            let _ = self.signal(Signal::KILL);
            let _ = self.child.wait();
        }
    }
}
