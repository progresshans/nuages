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
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    // Leave the group's leader waitable until all surviving children have
    // been signalled. Its process-group ID cannot be reused in the meantime.
    pub fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        match waitid(WaitId::Pid(self.id), options) {
            Ok(None) | Err(Errno::INTR) => Ok(None),
            Ok(Some(_)) => {
                self.signal(Signal::KILL)?;
                let status = self.child.wait()?;
                self.reaped = true;
                Ok(Some(status))
            }
            Err(error) => Err(error.into()),
        }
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
