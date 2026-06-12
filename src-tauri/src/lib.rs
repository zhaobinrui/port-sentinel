mod process;
mod scanner;

use process::TerminateResult;
use scanner::PortInfo;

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
    tauri::async_runtime::spawn_blocking(move || {
        process::terminate_process(pid, &expected_process_name, &expected_process_path)
    })
    .await
    .map_err(|error| format!("进程终止任务执行失败: {error}"))?
    .map_err(|error| error.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![list_ports, terminate_process])
        .run(tauri::generate_context!())
        .expect("运行 Port Sentinel 时发生错误");
}
