use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::process::Command;

const LSOF_PATH: &str = "/usr/sbin/lsof";
const PS_PATH: &str = "/bin/ps";

/// Complete port record returned to the frontend.
///
/// Keep security-relevant fields such as `can_terminate` derived on the Rust
/// side. The frontend may decorate service names, but it must not grant process
/// permissions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortInfo {
    pub protocol: String,
    pub local_address: String,
    pub local_port: u16,
    pub state: String,
    pub pid: u32,
    pub process_name: String,
    pub process_path: String,
    pub service_category: ServiceCategory,
    pub service_name: Option<String>,
    pub is_common_service: bool,
    pub can_terminate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceCategory {
    SystemApplication,
    LocalService,
}

#[derive(Debug)]
pub enum ScanError {
    #[cfg(not(target_os = "macos"))]
    UnsupportedPlatform,
    CommandFailed(String),
    Io(std::io::Error),
}

impl fmt::Display for ScanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::UnsupportedPlatform => write!(formatter, "当前版本仅支持 macOS"),
            Self::CommandFailed(message) => write!(formatter, "系统命令执行失败: {message}"),
            Self::Io(error) => write!(formatter, "无法执行系统命令: {error}"),
        }
    }
}

#[cfg(target_os = "macos")]
pub fn scan_ports() -> Result<Vec<PortInfo>, ScanError> {
    // Use fixed executable paths and fixed argument lists. Never accept a shell
    // command or arbitrary lsof arguments from the frontend.
    let mut records = run_lsof(&["-nP", "-iTCP", "-sTCP:LISTEN", "-FpcPnT"])?;
    records.extend(run_lsof(&["-nP", "-iUDP", "-FpcPnT"])?);

    // lsof gives socket ownership, while ps supplies UID and executable path.
    // Query all discovered PIDs in one call to avoid an external process per row.
    let pids = records
        .iter()
        .map(|record| record.pid)
        .collect::<HashSet<_>>();
    let processes = read_processes(&pids)?;
    let current_uid = current_uid()?;

    let mut ports = records
        .into_iter()
        .map(|record| {
            let process = processes.get(&record.pid);
            enrich_record(record, process, current_uid)
        })
        .collect::<Vec<_>>();

    // UDP and wildcard listeners can be repeated in lsof output. Deduplicate
    // fully enriched records before applying the default stable ordering.
    let mut seen = HashSet::new();
    ports.retain(|port| seen.insert(port.clone()));
    ports.sort_by(|left, right| {
        service_priority(left.local_port)
            .cmp(&service_priority(right.local_port))
            .then_with(|| {
                category_priority(left.service_category)
                    .cmp(&category_priority(right.service_category))
            })
            .then_with(|| left.local_port.cmp(&right.local_port))
            .then_with(|| left.protocol.cmp(&right.protocol))
            .then_with(|| left.process_name.cmp(&right.process_name))
    });

    Ok(ports)
}

#[cfg(not(target_os = "macos"))]
pub fn scan_ports() -> Result<Vec<PortInfo>, ScanError> {
    Err(ScanError::UnsupportedPlatform)
}

#[cfg(target_os = "macos")]
fn run_lsof(arguments: &[&str]) -> Result<Vec<PortRecord>, ScanError> {
    let output = Command::new(LSOF_PATH)
        .args(arguments)
        .output()
        .map_err(ScanError::Io)?;

    if !output.status.success() && output.stdout.is_empty() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(ScanError::CommandFailed(if message.is_empty() {
            format!("lsof 退出状态 {}", output.status)
        } else {
            message
        }));
    }

    Ok(parse_lsof(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(target_os = "macos")]
fn read_processes(pids: &HashSet<u32>) -> Result<HashMap<u32, ProcessInfo>, ScanError> {
    if pids.is_empty() {
        return Ok(HashMap::new());
    }

    let pid_list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let output = Command::new(PS_PATH)
        .args(["-p", &pid_list, "-o", "pid=,uid=,comm="])
        .output()
        .map_err(ScanError::Io)?;

    if !output.status.success() {
        return Err(ScanError::CommandFailed(format!(
            "ps 退出状态 {}",
            output.status
        )));
    }

    Ok(parse_processes(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(target_os = "macos")]
fn current_uid() -> Result<u32, ScanError> {
    let output = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(ScanError::Io)?;
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .map_err(|_| ScanError::CommandFailed("无法读取当前用户 UID".to_owned()))
}

fn enrich_record(record: PortRecord, process: Option<&ProcessInfo>, current_uid: u32) -> PortInfo {
    let process_path = process.map(|value| value.path.clone()).unwrap_or_default();
    let uid = process.map(|value| value.uid);
    let service_category = classify_process(uid, &process_path);
    let known_service = known_service(record.local_port);

    PortInfo {
        protocol: record.protocol,
        local_address: record.local_address,
        local_port: record.local_port,
        state: record.state,
        pid: record.pid,
        process_name: record.process_name,
        process_path,
        service_category,
        service_name: known_service.map(|service| service.name.to_owned()),
        is_common_service: known_service.is_some(),
        // This is only an early UI decision. process::terminate_process repeats
        // all checks immediately before SIGTERM to prevent PID reuse races.
        can_terminate: record.pid > 1
            && uid == Some(current_uid)
            && service_category == ServiceCategory::LocalService,
    }
}

fn classify_process(uid: Option<u32>, path: &str) -> ServiceCategory {
    let is_system_path = ["/System/", "/usr/libexec/", "/usr/sbin/", "/Library/Apple/"]
        .iter()
        .any(|prefix| path.starts_with(prefix));

    if uid == Some(0) || is_system_path {
        ServiceCategory::SystemApplication
    } else {
        ServiceCategory::LocalService
    }
}

fn category_priority(category: ServiceCategory) -> u8 {
    match category {
        ServiceCategory::LocalService => 0,
        ServiceCategory::SystemApplication => 1,
    }
}

fn known_service(port: u16) -> Option<KnownService> {
    // Order here controls backend default priority. Manual frontend favorites
    // are applied separately and always take precedence in the displayed list.
    let service = match port {
        5432 => KnownService::new("PostgreSQL", 0),
        3306 => KnownService::new("MySQL", 1),
        6379 => KnownService::new("Redis", 2),
        9200 => KnownService::new("Elasticsearch", 3),
        9300 => KnownService::new("Elasticsearch Transport", 4),
        27017 => KnownService::new("MongoDB", 5),
        11211 => KnownService::new("Memcached", 6),
        5672 => KnownService::new("RabbitMQ", 7),
        15672 => KnownService::new("RabbitMQ Console", 8),
        9092 => KnownService::new("Kafka", 9),
        2181 => KnownService::new("ZooKeeper", 10),
        8080 => KnownService::new("HTTP Dev Server", 11),
        3000 => KnownService::new("Web Dev Server", 12),
        5173 => KnownService::new("Vite", 13),
        _ => return None,
    };
    Some(service)
}

fn service_priority(port: u16) -> u16 {
    known_service(port)
        .map(|service| service.priority)
        .unwrap_or(u16::MAX)
}

#[derive(Clone, Copy)]
struct KnownService {
    name: &'static str,
    priority: u16,
}

impl KnownService {
    const fn new(name: &'static str, priority: u16) -> Self {
        Self { name, priority }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PortRecord {
    protocol: String,
    local_address: String,
    local_port: u16,
    state: String,
    pid: u32,
    process_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub uid: u32,
    pub path: String,
}

fn parse_lsof(output: &str) -> Vec<PortRecord> {
    // lsof -F is a stateful field stream: process fields stay active while file
    // fields change. Flush the previous file whenever a new p/f record begins.
    let mut ports = Vec::new();
    let mut process = ProcessFields::default();
    let mut file = FileFields::default();

    for line in output.lines() {
        let Some((field, value)) = line.split_at_checked(1) else {
            continue;
        };

        match field {
            "p" => {
                push_file(&mut ports, &process, &file);
                process = ProcessFields {
                    pid: value.parse().ok(),
                    name: String::new(),
                };
                file = FileFields::default();
            }
            "c" => process.name = value.to_owned(),
            "f" => {
                push_file(&mut ports, &process, &file);
                file = FileFields::default();
            }
            "P" => file.protocol = value.to_owned(),
            "n" => file.endpoint = value.to_owned(),
            "T" if value == "ST=LISTEN" => file.state = "LISTEN".to_owned(),
            _ => {}
        }
    }

    push_file(&mut ports, &process, &file);
    ports
}

fn push_file(ports: &mut Vec<PortRecord>, process: &ProcessFields, file: &FileFields) {
    let (Some(pid), Some((address, port))) = (process.pid, parse_endpoint(&file.endpoint)) else {
        return;
    };

    if !matches!(file.protocol.as_str(), "TCP" | "UDP") {
        return;
    }

    ports.push(PortRecord {
        protocol: file.protocol.clone(),
        local_address: address,
        local_port: port,
        state: if file.protocol == "UDP" {
            "UNCONN".to_owned()
        } else {
            file.state.clone()
        },
        pid,
        process_name: process.name.clone(),
    });
}

fn parse_processes(output: &str) -> HashMap<u32, ProcessInfo> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let uid = fields.next()?.parse().ok()?;
            let path = fields.collect::<Vec<_>>().join(" ");
            if path.is_empty() {
                return None;
            }
            Some((pid, ProcessInfo { uid, path }))
        })
        .collect()
}

fn parse_endpoint(endpoint: &str) -> Option<(String, u16)> {
    // Connected sockets include "local->remote"; only the local endpoint is
    // relevant. rsplit_once also preserves IPv6 addresses before the last colon.
    let local = endpoint.split("->").next()?;
    let (address, port) = local.rsplit_once(':')?;
    let port = port.parse().ok()?;
    let address = address
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(address)
        .to_owned();

    Some((address, port))
}

#[derive(Default)]
struct ProcessFields {
    pid: Option<u32>,
    name: String,
}

#[derive(Default)]
struct FileFields {
    protocol: String,
    endpoint: String,
    state: String,
}

#[cfg(test)]
mod tests {
    use super::{
        classify_process, enrich_record, parse_endpoint, parse_lsof, parse_processes,
        service_priority, PortRecord, ProcessInfo, ServiceCategory,
    };
    use std::collections::HashMap;
    #[cfg(target_os = "macos")]
    use std::net::TcpListener;

    #[test]
    fn parses_tcp_and_udp_records() {
        let input = "\
p803
cControlCenter
f9
PTCP
n*:7000
TST=LISTEN
p14574
cDesktop App
f3
PUDP
n127.0.0.1:52749
";

        assert_eq!(
            parse_lsof(input),
            vec![
                PortRecord {
                    protocol: "TCP".to_owned(),
                    local_address: "*".to_owned(),
                    local_port: 7000,
                    state: "LISTEN".to_owned(),
                    pid: 803,
                    process_name: "ControlCenter".to_owned(),
                },
                PortRecord {
                    protocol: "UDP".to_owned(),
                    local_address: "127.0.0.1".to_owned(),
                    local_port: 52749,
                    state: "UNCONN".to_owned(),
                    pid: 14574,
                    process_name: "Desktop App".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn parses_process_uid_and_path() {
        assert_eq!(
            parse_processes(
                "  803     501 /System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter\n\
                 14605     501 /opt/homebrew/bin/postgres\n"
            ),
            HashMap::from([
                (
                    803,
                    ProcessInfo {
                        uid: 501,
                        path: "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter".to_owned(),
                    },
                ),
                (
                    14605,
                    ProcessInfo {
                        uid: 501,
                        path: "/opt/homebrew/bin/postgres".to_owned(),
                    },
                ),
            ])
        );
    }

    #[test]
    fn classifies_system_and_local_processes() {
        assert_eq!(
            classify_process(Some(501), "/System/Library/CoreServices/Finder.app/Finder"),
            ServiceCategory::SystemApplication
        );
        assert_eq!(
            classify_process(Some(0), "/opt/custom/service"),
            ServiceCategory::SystemApplication
        );
        assert_eq!(
            classify_process(Some(501), "/opt/homebrew/bin/postgres"),
            ServiceCategory::LocalService
        );
    }

    #[test]
    fn marks_common_service_and_termination_permission() {
        let record = PortRecord {
            protocol: "TCP".to_owned(),
            local_address: "127.0.0.1".to_owned(),
            local_port: 5432,
            state: "LISTEN".to_owned(),
            pid: 14605,
            process_name: "postgres".to_owned(),
        };
        let process = ProcessInfo {
            uid: 501,
            path: "/opt/homebrew/bin/postgres".to_owned(),
        };
        let port = enrich_record(record, Some(&process), 501);

        assert_eq!(port.service_name.as_deref(), Some("PostgreSQL"));
        assert!(port.is_common_service);
        assert!(port.can_terminate);
        assert!(service_priority(5432) < service_priority(7000));
    }

    #[test]
    fn ignores_udp_records_without_a_numeric_port() {
        let input = "p657\ncidentityservicesd\nf7\nPUDP\nn*:*\n";
        assert!(parse_lsof(input).is_empty());
    }

    #[test]
    fn parses_ipv6_and_connected_endpoints() {
        assert_eq!(parse_endpoint("[::1]:5432"), Some(("::1".to_owned(), 5432)));
        assert_eq!(
            parse_endpoint("127.0.0.1:5353->127.0.0.1:9999"),
            Some(("127.0.0.1".to_owned(), 5353))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn discovers_a_real_temporary_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind temporary listener");
        let port = listener.local_addr().expect("read listener address").port();
        let current_pid = std::process::id();

        let ports = super::scan_ports().expect("scan ports");
        assert!(ports
            .iter()
            .any(|record| record.local_port == port && record.pid == current_pid));
    }
}
