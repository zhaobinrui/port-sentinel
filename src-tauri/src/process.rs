use crate::scanner::{ProcessInfo, ServiceCategory};
use serde::Serialize;
use std::fmt;
use std::process::Command;

const PS_PATH: &str = "/bin/ps";
const KILL_PATH: &str = "/bin/kill";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminateResult {
    pub pid: u32,
    pub process_name: String,
}

#[derive(Debug)]
pub enum TerminateError {
    InvalidPid,
    ProcessNotFound,
    ProcessChanged,
    SystemProcess,
    PermissionDenied,
    CommandFailed(String),
    Io(std::io::Error),
}

impl fmt::Display for TerminateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPid => write!(formatter, "禁止终止 PID 0 或 PID 1"),
            Self::ProcessNotFound => write!(formatter, "进程已退出，请刷新列表"),
            Self::ProcessChanged => write!(formatter, "PID 对应的进程已发生变化，请刷新后重试"),
            Self::SystemProcess => write!(formatter, "为保护系统稳定，禁止终止系统应用"),
            Self::PermissionDenied => write!(formatter, "只能终止当前用户拥有的本地服务"),
            Self::CommandFailed(message) => write!(formatter, "终止进程失败: {message}"),
            Self::Io(error) => write!(formatter, "无法执行终止操作: {error}"),
        }
    }
}

pub fn terminate_process(
    pid: u32,
    expected_process_name: &str,
    expected_process_path: &str,
) -> Result<TerminateResult, TerminateError> {
    // PID 0 and 1 are always protected, regardless of ownership or path.
    if pid <= 1 {
        return Err(TerminateError::InvalidPid);
    }

    // Re-read the live process immediately before termination. This prevents a
    // stale frontend row from terminating an unrelated process after PID reuse.
    let current_uid = current_uid()?;
    let (_, process) = read_process(pid)?;
    if process.path != expected_process_path {
        return Err(TerminateError::ProcessChanged);
    }

    let category = classify_process(process.uid, &process.path);
    if category == ServiceCategory::SystemApplication {
        return Err(TerminateError::SystemProcess);
    }
    if process.uid != current_uid {
        return Err(TerminateError::PermissionDenied);
    }

    // Use the fixed /bin/kill executable directly. Do not introduce a shell or
    // accept a signal name from the frontend without a separate safety review.
    let output = Command::new(KILL_PATH)
        .args(["-TERM", &pid.to_string()])
        .output()
        .map_err(TerminateError::Io)?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(TerminateError::CommandFailed(if message.is_empty() {
            format!("kill 退出状态 {}", output.status)
        } else {
            message
        }));
    }

    Ok(TerminateResult {
        pid,
        process_name: expected_process_name.to_owned(),
    })
}

fn read_process(pid: u32) -> Result<(String, ProcessInfo), TerminateError> {
    let output = Command::new(PS_PATH)
        .args(["-p", &pid.to_string(), "-o", "uid=,comm="])
        .output()
        .map_err(TerminateError::Io)?;
    let line = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if line.is_empty() {
        return Err(TerminateError::ProcessNotFound);
    }

    let mut fields = line.split_whitespace();
    let uid = fields
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or(TerminateError::ProcessNotFound)?;
    let path = fields.collect::<Vec<_>>().join(" ");
    if path.is_empty() {
        return Err(TerminateError::ProcessNotFound);
    }
    let name = path
        .rsplit('/')
        .next()
        .filter(|value| !value.is_empty())
        .unwrap_or(&path)
        .to_owned();

    Ok((name, ProcessInfo { uid, path }))
}

fn current_uid() -> Result<u32, TerminateError> {
    let output = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(TerminateError::Io)?;
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .map_err(|_| TerminateError::CommandFailed("无法读取当前用户 UID".to_owned()))
}

fn classify_process(uid: u32, path: &str) -> ServiceCategory {
    if uid == 0
        || ["/System/", "/usr/libexec/", "/usr/sbin/", "/Library/Apple/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
    {
        ServiceCategory::SystemApplication
    } else {
        ServiceCategory::LocalService
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{read_process, terminate_process};
    use std::process::Command;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn terminates_a_owned_temporary_process() {
        let mut child = Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("start temporary process");
        let pid = child.id();
        let (name, process) = read_process(pid).expect("inspect temporary process");

        let result =
            terminate_process(pid, &name, &process.path).expect("terminate temporary process");
        assert_eq!(result.pid, pid);

        for _ in 0..20 {
            if child.try_wait().expect("poll temporary process").is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }

        child.kill().expect("clean up temporary process");
        panic!("temporary process did not exit after SIGTERM");
    }
}
