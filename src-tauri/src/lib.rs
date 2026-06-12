mod process;
mod scanner;

use process::TerminateResult;
use scanner::PortInfo;

// Blocking system inspection must run outside Tauri's async command executor.
#[tauri::command]
async fn list_ports() -> Result<Vec<PortInfo>, String> {
    tauri::async_runtime::spawn_blocking(scanner::scan_ports)
        .await
        .map_err(|error| format!("端口扫描任务执行失败: {error}"))?
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn terminate_process(
    pid: u32,
    expected_process_name: String,
    expected_process_path: String,
) -> Result<TerminateResult, String> {
    // The frontend supplies expected identity data, but process.rs treats it as
    // an assertion and verifies it against the live process before SIGTERM.
    tauri::async_runtime::spawn_blocking(move || {
        process::terminate_process(pid, &expected_process_name, &expected_process_path)
    })
    .await
    .map_err(|error| format!("进程终止任务执行失败: {error}"))?
    .map_err(|error| error.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Only explicitly registered commands are callable from the WebView.
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![list_ports, terminate_process])
        .run(tauri::generate_context!())
        .expect("运行 Port Sentinel 时发生错误");
}
