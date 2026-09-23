use std::ffi::OsStr;
use std::process::{Child, Command};
use std::time::Duration;

pub(super) const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(1);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub(super) fn pipeline_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(super) fn kill_process_tree(child: &mut Child) {
    kill_descendants(child);
    let _ = child.kill();
}

#[cfg(unix)]
fn kill_descendants(child: &Child) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
}

#[cfg(windows)]
fn kill_descendants(child: &Child) {
    use std::process::Stdio;
    let _ = pipeline_command("taskkill")
        .args(["/F", "/T", "/PID"])
        .arg(child.id().to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use std::thread;

    #[test]
    fn killing_the_tree_closes_pipes_held_by_grandchildren() {
        let mut child = pipeline_command("/bin/sh")
            .args(["-c", "sleep 30 & echo started; wait"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("shell starts");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout was piped"));
        let mut first_line = String::new();
        stdout.read_line(&mut first_line).expect("first line");

        kill_process_tree(&mut child);
        child.wait().expect("shell is reaped");
        let (sender, receiver) = crossbeam_channel::bounded(1);
        thread::spawn(move || {
            let mut rest = Vec::new();
            let _ = sender.send(stdout.read_to_end(&mut rest).map(|_| rest));
        });

        assert_eq!(first_line, "started\n");
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Ok(Ok(rest)) if rest.is_empty()
        ));
    }
}
