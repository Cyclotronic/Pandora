//! Cross-platform OS Background Service Manager & Runtime (`Windows Service` + `Linux systemd`)
//! for both standalone binaries (`57xxCal` and `3458aStudy`), plus local LAN IPv4 discovery.
//!
//! Capabilities:
//! 1. **Windows Service (`SCM` / `advapi32.dll`)**:
//!    - Built-in `--run-service` dispatcher (`SERVICE_WIN32_OWN_PROCESS`) with clean
//!      `SERVICE_CONTROL_STOP` / `SERVICE_CONTROL_SHUTDOWN` handling (places instruments in
//!      `LOCAL` / `STANDBY` before exit).
//!    - One-click `Install`, `Start`, `Stop`, `Restart`, `Query Status`, and `Uninstall` via `sc.exe`,
//!      with optional UAC elevation (`Start-Process -Verb RunAs`) when the GUI runs unprivileged.
//! 2. **Linux `systemd` Service (User `--user` & System `/etc/systemd/system`)**:
//!    - Generates hardened, ready-to-enable `57xxcal.service` and `3458astudy.service` unit files
//!      on any OS (`--write-systemd <PATH>` or from the `Web & Service` GUI tab).
//!    - Native `systemctl` (`--user` or `pkexec`/`sudo` system) `Install & Enable`, `Start`,
//!      `Stop`, `Restart`, `Status`, and `Uninstall` controls on Linux hosts.

use crate::AppFlavor;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsServiceState {
    Checking,
    Running,
    Stopped,
    NotInstalled,
    Unknown(String),
}

impl OsServiceState {
    pub fn badge_text(&self) -> &'static str {
        match self {
            Self::Checking => "CHECKING...",
            Self::Running => "SERVICE RUNNING",
            Self::Stopped => "INSTALLED (STOPPED)",
            Self::NotInstalled => "NOT INSTALLED",
            Self::Unknown(_) => "STATUS UNKNOWN",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsServiceAction {
    QueryStatus,
    Install,
    Start,
    Stop,
    Restart,
    Uninstall,
}

impl OsServiceAction {
    pub fn control_verb(self) -> Option<&'static str> {
        match self {
            Self::Start => Some("start"),
            Self::Stop => Some("stop"),
            Self::Restart => Some("restart"),
            Self::Uninstall => Some("uninstall"),
            Self::QueryStatus | Self::Install => None,
        }
    }

    pub fn progress_label(self) -> &'static str {
        match self {
            Self::QueryStatus => "Checking OS service status...",
            Self::Install => "Installing background OS service...",
            Self::Start => "Starting background OS service...",
            Self::Stop => "Stopping background OS service...",
            Self::Restart => "Restarting background OS service...",
            Self::Uninstall => "Stopping & removing background OS service...",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OsServiceAsyncResult {
    pub state: OsServiceState,
    pub message: String,
    pub log_entry: Option<(pandora_core::LogLevel, String)>,
}

/// Build a `Command` that suppresses console window flashes on Windows (`CREATE_NO_WINDOW`).
#[cfg(windows)]
fn hidden_command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Build a `Command` on non-Windows platforms where `CREATE_NO_WINDOW` does not apply.
#[cfg(not(windows))]
fn hidden_command(program: &str) -> Command {
    Command::new(program)
}

#[derive(Debug, Clone)]
pub struct ServiceInstallSpec {
    pub flavor: AppFlavor,
    pub exe_path: PathBuf,
    pub working_dir: PathBuf,
    pub config_path: PathBuf,
    pub web_bind: String,
    pub auto_start_on_boot: bool,
    pub linux_user_mode: bool,
    pub linux_run_as_user: String,
}

impl ServiceInstallSpec {
    pub fn default_for(flavor: AppFlavor, store_path: Option<&Path>, web_bind: &str) -> Self {
        let exe_path = std::env::current_exe().unwrap_or_else(|_| {
            if cfg!(windows) {
                PathBuf::from(format!("{}.exe", flavor.bin_name()))
            } else {
                PathBuf::from(format!("/usr/local/bin/{}", flavor.bin_name()))
            }
        });
        let working_dir = exe_path
            .parent()
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));

        let config_path = store_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| working_dir.join(flavor.default_store_filename()));

        let current_user = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "metrology".to_string());

        Self {
            flavor,
            exe_path,
            working_dir,
            config_path,
            web_bind: if web_bind.trim().is_empty() {
                format!("0.0.0.0:{}", pandora_core::DEFAULT_WEB_PORT)
            } else {
                web_bind.trim().to_string()
            },
            auto_start_on_boot: true,
            linux_user_mode: !cfg!(windows),
            linux_run_as_user: current_user,
        }
    }

    pub fn windows_service_name(&self) -> &'static str {
        match self.flavor {
            AppFlavor::Calibration => "PandoraCalibrationService",
            AppFlavor::Cal57xx => "Pandora57xxService",
            AppFlavor::Study3458a => "Pandora3458aService",
            AppFlavor::Datron4708 => "PandoraDatronService",
        }
    }

    pub fn windows_display_name(&self) -> &'static str {
        match self.flavor {
            AppFlavor::Calibration => "Pandora - Calibration Suite & Web Service",
            AppFlavor::Cal57xx => "Pandora - 5700A/5720A/5730A Metrology & Web Service",
            AppFlavor::Study3458a => "Pandora - 3458A Stability Lab & Web Service",
            AppFlavor::Datron4708 => "Pandora - Datron 4708/4808 Metrology & Web Service",
        }
    }

    pub fn systemd_unit_filename(&self) -> &'static str {
        match self.flavor {
            AppFlavor::Calibration => "pandora-calibration.service",
            AppFlavor::Cal57xx => "pandora-57xx.service",
            AppFlavor::Study3458a => "pandora-3458a.service",
            AppFlavor::Datron4708 => "pandora-datron.service",
        }
    }

    pub fn launchd_label(&self) -> &'static str {
        match self.flavor {
            AppFlavor::Calibration => "io.github.cyclotronic.pandora-calibration",
            AppFlavor::Cal57xx => "io.github.cyclotronic.pandora-57xx",
            AppFlavor::Study3458a => "io.github.cyclotronic.pandora-3458a",
            AppFlavor::Datron4708 => "io.github.cyclotronic.pandora-datron",
        }
    }

    pub fn launchd_plist_filename(&self) -> &'static str {
        match self.flavor {
            AppFlavor::Calibration => "io.github.cyclotronic.pandora-calibration.plist",
            AppFlavor::Cal57xx => "io.github.cyclotronic.pandora-57xx.plist",
            AppFlavor::Study3458a => "io.github.cyclotronic.pandora-3458a.plist",
            AppFlavor::Datron4708 => "io.github.cyclotronic.pandora-datron.plist",
        }
    }

    pub fn launchd_target_path(&self) -> PathBuf {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library/LaunchAgents")
                .join(self.launchd_plist_filename());
        }
        PathBuf::from("/Library/LaunchDaemons").join(self.launchd_plist_filename())
    }

    pub fn systemd_target_path(&self) -> PathBuf {
        if self.linux_user_mode {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                return PathBuf::from(xdg)
                    .join("systemd/user")
                    .join(self.systemd_unit_filename());
            }
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".config/systemd/user")
                    .join(self.systemd_unit_filename());
            }
        }
        PathBuf::from("/etc/systemd/system").join(self.systemd_unit_filename())
    }
}

/// Pure local routing-table lookup (zero packets transmitted) to discover the host's primary LAN IPv4.
pub fn detect_primary_lan_ipv4() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    let s = ip.to_string();
    if s == "0.0.0.0" || s.starts_with("127.") {
        None
    } else {
        Some(s)
    }
}

/// Generates a complete, production-ready Linux `systemd` `.service` unit file for either
/// `57xxCal` (`57xxcal.service`) or `3458aStudy` (`3458astudy.service`).
pub fn generate_systemd_unit(spec: &ServiceInstallSpec) -> String {
    let desc = match spec.flavor {
        AppFlavor::Calibration => "Pandora - Unified Calibration Suite & Web Daemon",
        AppFlavor::Cal57xx => "Pandora - 5700A/5720A/5730A Metrology, Verification & Web Daemon",
        AppFlavor::Study3458a => "Pandora - 3458A Stability Lab & Web Daemon",
        AppFlavor::Datron4708 => "Pandora - Datron 4708/4808 Metrology, Verification & Web Daemon",
    };
    let exe_s = spec.exe_path.display().to_string().replace('\\', "/");
    let wd_s = spec.working_dir.display().to_string().replace('\\', "/");
    let cfg_s = spec.config_path.display().to_string().replace('\\', "/");
    let bind = spec.web_bind.trim();
    let wanted_by = if spec.linux_user_mode {
        "default.target"
    } else {
        "multi-user.target"
    };
    let user_line = if spec.linux_user_mode || spec.linux_run_as_user.trim().is_empty() {
        String::new()
    } else {
        format!("User={}\n", spec.linux_run_as_user.trim())
    };

    format!(
        "[Unit]\n\
         Description={desc}\n\
         Documentation=https://github.com/Cyclotronic/Pandora\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         {user_line}\
         WorkingDirectory=\"{wd_s}\"\n\
         Environment=RUST_LOG=info\n\
         ExecStart=\"{exe_s}\" --headless --web {bind} --config \"{cfg_s}\"\n\
         Restart=always\n\
         RestartSec=5\n\
         TimeoutStopSec=15\n\
         NoNewPrivileges=true\n\
         StandardOutput=journal\n\
         StandardError=journal\n\
         \n\
         [Install]\n\
         WantedBy={wanted_by}\n"
    )
}

/// Generates a self-contained PowerShell installer/controller script (`.ps1`) for Windows Services.
pub fn generate_windows_service_ps1(spec: &ServiceInstallSpec) -> String {
    let svc = spec.windows_service_name();
    let disp = spec.windows_display_name();
    let exe = spec.exe_path.display();
    let cfg = spec.config_path.display();
    let bind = spec.web_bind.trim();
    let start_mode = if spec.auto_start_on_boot {
        "auto"
    } else {
        "demand"
    };

    format!(
        "# PowerShell Windows Service Helper for {svc}\n\
         # Run in an elevated (Administrator) PowerShell session:\n\
         param(\n\
             [ValidateSet('install', 'start', 'stop', 'restart', 'status', 'uninstall')]\n\
             [string]$Action = 'install'\n\
         )\n\
         $ServiceName = '{svc}'\n\
         $DisplayName = '{disp}'\n\
         $BinCmd = '\"{exe}\" --run-service --web {bind} --config \"{cfg}\"'\n\
         \n\
         switch ($Action) {{\n\
             'install' {{\n\
                 sc.exe create $ServiceName binPath= $BinCmd start= {start_mode} DisplayName= $DisplayName\n\
                 sc.exe description $ServiceName 'Headless GPIB metrology engine and HTTP/JSON web interface (default port 6380, PIN 901).'\n\
                 sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/5000/restart/10000\n\
                 sc.exe start $ServiceName\n\
             }}\n\
             'start'     {{ sc.exe start $ServiceName }}\n\
             'stop'      {{ sc.exe stop $ServiceName }}\n\
             'restart'   {{ sc.exe stop $ServiceName; Start-Sleep -Seconds 2; sc.exe start $ServiceName }}\n\
             'status'    {{ sc.exe query $ServiceName }}\n\
             'uninstall' {{ sc.exe stop $ServiceName; Start-Sleep -Seconds 2; sc.exe delete $ServiceName }}\n\
         }}\n"
    )
}

pub fn validate_service_spec(spec: &ServiceInstallSpec) -> Result<(), String> {
    let bind = spec.web_bind.trim();
    SocketAddr::from_str(bind)
        .map_err(|e| format!("Invalid web bind socket address '{bind}': {e}"))?;

    let forbidden = ['"', '\'', '\r', '\n', '\0', ';', '&', '|', '`'];
    let check_field = |label: &str, val: &str| -> Result<(), String> {
        if let Some(bad) = val.chars().find(|c| forbidden.contains(c)) {
            return Err(format!(
                "Invalid character {bad:?} in {label}; quotes, control characters, and shell metacharacters are forbidden."
            ));
        }
        Ok(())
    };

    check_field("exe_path", &spec.exe_path.display().to_string())?;
    check_field("working_dir", &spec.working_dir.display().to_string())?;
    check_field("config_path", &spec.config_path.display().to_string())?;
    check_field("linux_run_as_user", &spec.linux_run_as_user)?;

    let user = spec.linux_run_as_user.trim();
    if !spec.linux_user_mode && !user.is_empty() && !is_valid_linux_username(user) {
        return Err(format!(
            "Invalid Linux service user '{user}': must match ^[a-z_][a-z0-9_-]{{0,31}}$."
        ));
    }
    Ok(())
}

/// Runs the same non-loopback Control PIN policy enforced by `spawn_web_server` before installing
/// an OS service so `--install-service` never creates a LAN service that immediately refuses to start.
pub fn validate_service_install_security(spec: &ServiceInstallSpec) -> Result<(), String> {
    let bind = spec.web_bind.trim();
    let addr = SocketAddr::from_str(bind)
        .map_err(|e| format!("Invalid web bind socket address '{bind}': {e}"))?;
    if !addr.ip().is_loopback() {
        let store =
            crate::presets::UserProfilesStore::load_for_flavor(&spec.config_path, spec.flavor);
        let sec = store
            .last_session
            .map(|s| s.web_security)
            .unwrap_or_default();
        if let Err(reason) = crate::web_server::validate_lan_bind_security(&sec, bind) {
            return Err(format!(
                "{reason} (Configure a custom PIN via `--set-pin <PIN>` or Options -> Web UI before installing on `{bind}`, or bind to loopback `127.0.0.1:{}`.)",
                addr.port()
            ));
        }
    }
    Ok(())
}

fn is_valid_linux_username(user: &str) -> bool {
    let bytes = user.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    let first_ok = matches!(bytes[0], b'a'..=b'z' | b'_');
    let rest_ok = bytes[1..]
        .iter()
        .all(|&b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
    first_ok && rest_ok
}

#[cfg(any(target_os = "windows", test))]
fn encode_powershell_utf16le_base64(script: &str) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(any(target_os = "windows", test))]
fn is_windows_access_denied(combined: &str) -> bool {
    let lower = combined.to_ascii_lowercase();
    lower.contains("access is denied")
        || lower.contains("error_access_denied")
        || lower.contains("os error 5")
        || lower.contains("failed 5:")
        || combined
            .split_whitespace()
            .any(|tok| tok == "5:" || tok == "5")
}

pub fn write_systemd_unit_file(spec: &ServiceInstallSpec, path: &Path) -> Result<PathBuf, String> {
    validate_service_spec(spec)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
    }
    let content = generate_systemd_unit(spec);
    std::fs::write(path, content.as_bytes())
        .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(path.to_path_buf())
}

pub fn write_windows_ps1_file(spec: &ServiceInstallSpec, path: &Path) -> Result<PathBuf, String> {
    validate_service_spec(spec)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
    }
    let content = generate_windows_service_ps1(spec);
    std::fs::write(path, content.as_bytes())
        .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(path.to_path_buf())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Generates a macOS `launchd` LaunchAgent `.plist` file (`~/Library/LaunchAgents/`).
pub fn generate_macos_launchd_plist(spec: &ServiceInstallSpec) -> String {
    let label = spec.launchd_label();
    let exe_s = xml_escape(&spec.exe_path.display().to_string());
    let wd_s = xml_escape(&spec.working_dir.display().to_string());
    let cfg_s = xml_escape(&spec.config_path.display().to_string());
    let bind_s = xml_escape(spec.web_bind.trim());
    let run_at_load = if spec.auto_start_on_boot {
        "<true/>"
    } else {
        "<false/>"
    };

    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
           <key>Label</key>\n\
           <string>{label}</string>\n\
           <key>ProgramArguments</key>\n\
           <array>\n\
             <string>{exe_s}</string>\n\
             <string>--headless</string>\n\
             <string>--web</string>\n\
             <string>{bind_s}</string>\n\
             <string>--config</string>\n\
             <string>{cfg_s}</string>\n\
           </array>\n\
           <key>WorkingDirectory</key>\n\
           <string>{wd_s}</string>\n\
           <key>EnvironmentVariables</key>\n\
           <dict>\n\
             <key>RUST_LOG</key>\n\
             <string>info</string>\n\
           </dict>\n\
           <key>RunAtLoad</key>\n\
           {run_at_load}\n\
           <key>KeepAlive</key>\n\
           <true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

pub fn write_macos_launchd_plist_file(
    spec: &ServiceInstallSpec,
    path: &Path,
) -> Result<PathBuf, String> {
    validate_service_spec(spec)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
    }
    let content = generate_macos_launchd_plist(spec);
    std::fs::write(path, content.as_bytes())
        .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(path.to_path_buf())
}

// ============================================================================
// Live OS Service Query & Control (Windows SCM `sc.exe` + Linux `systemctl`)
// ============================================================================

pub fn query_os_service_status(spec: &ServiceInstallSpec) -> (OsServiceState, String) {
    if cfg!(windows) {
        let svc = spec.windows_service_name();
        match hidden_command("sc.exe").args(["query", svc]).output() {
            Ok(out) => {
                let txt = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let upper = txt.to_ascii_uppercase();
                if upper.contains("1060") || upper.contains("DOES NOT EXIST") {
                    (
                        OsServiceState::NotInstalled,
                        format!("Windows Service '{svc}' is not installed."),
                    )
                } else if upper.contains("RUNNING") {
                    (
                        OsServiceState::Running,
                        format!("Windows Service '{svc}' is RUNNING."),
                    )
                } else if upper.contains("STOPPED") || upper.contains("STOP_PENDING") {
                    (
                        OsServiceState::Stopped,
                        format!("Windows Service '{svc}' is installed (STOPPED)."),
                    )
                } else {
                    (
                        OsServiceState::Unknown(txt.trim().to_string()),
                        txt.lines().next().unwrap_or("Unknown state").to_string(),
                    )
                }
            }
            Err(e) => (
                OsServiceState::Unknown(e.to_string()),
                format!("Could not invoke sc.exe: {e}"),
            ),
        }
    } else if cfg!(target_os = "linux") {
        let unit = spec.systemd_unit_filename();
        let mut cmd = Command::new("systemctl");
        if spec.linux_user_mode {
            cmd.arg("--user");
        }
        cmd.args(["is-active", unit]);
        match cmd.output() {
            Ok(out) => {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if s == "active" {
                    (
                        OsServiceState::Running,
                        format!("systemd unit '{unit}' is active (running)."),
                    )
                } else {
                    let unit_file = spec.systemd_target_path();
                    if unit_file.exists() {
                        (
                            OsServiceState::Stopped,
                            format!("systemd unit '{unit}' is installed ({s})."),
                        )
                    } else {
                        (
                            OsServiceState::NotInstalled,
                            format!("systemd unit '{unit}' is not installed."),
                        )
                    }
                }
            }
            Err(e) => (
                OsServiceState::Unknown(e.to_string()),
                format!("systemctl not available: {e}"),
            ),
        }
    } else if cfg!(target_os = "macos") {
        let label = spec.launchd_label();
        let plist = spec.launchd_target_path();
        match Command::new("/bin/launchctl")
            .args(["list", label])
            .output()
        {
            Ok(out) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout);
                if s.contains("\"PID\"") || (!s.starts_with('{') && !s.starts_with('-')) {
                    (
                        OsServiceState::Running,
                        format!("macOS LaunchAgent '{label}' is loaded and running."),
                    )
                } else {
                    (
                        OsServiceState::Stopped,
                        format!("macOS LaunchAgent '{label}' is loaded (stopped)."),
                    )
                }
            }
            Ok(_) => {
                if plist.exists() {
                    (
                        OsServiceState::Stopped,
                        format!(
                            "macOS LaunchAgent plist exists at {} (unloaded).",
                            plist.display()
                        ),
                    )
                } else {
                    (
                        OsServiceState::NotInstalled,
                        format!("macOS LaunchAgent '{label}' is not installed."),
                    )
                }
            }
            Err(e) => (
                OsServiceState::Unknown(e.to_string()),
                format!("launchctl not available: {e}"),
            ),
        }
    } else {
        (
            OsServiceState::NotInstalled,
            "Service control targets Windows Services (SCM), Linux systemd, and macOS launchd."
                .to_string(),
        )
    }
}

#[cfg(windows)]
fn run_windows_elevated_powershell(ps_commands: &str) -> Result<String, String> {
    let encoded = encode_powershell_utf16le_base64(ps_commands);
    let launch = format!(
        "$p = Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand','{encoded}' -Verb RunAs -Wait -PassThru; exit $p.ExitCode"
    );
    let out = hidden_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &launch])
        .output()
        .map_err(|e| format!("Failed to launch UAC prompt: {e}"))?;
    if out.status.success() {
        Ok("Elevated Windows Service operation completed.".to_string())
    } else {
        Err(format!(
            "Elevated service command exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

pub fn install_os_service(
    spec: &ServiceInstallSpec,
    allow_elevate: bool,
) -> Result<String, String> {
    validate_service_spec(spec)?;
    validate_service_install_security(spec)?;
    if cfg!(windows) {
        let svc = spec.windows_service_name();
        let disp = spec.windows_display_name();
        let start_mode = if spec.auto_start_on_boot {
            "auto"
        } else {
            "demand"
        };
        let bin_cmd = format!(
            "\"{}\" --run-service --web {} --config \"{}\"",
            spec.exe_path.display(),
            spec.web_bind.trim(),
            spec.config_path.display()
        );

        let out = hidden_command("sc.exe")
            .args([
                "create",
                svc,
                "binPath=",
                &bin_cmd,
                "start=",
                start_mode,
                "DisplayName=",
                disp,
            ])
            .output()
            .map_err(|e| format!("Failed running sc.exe: {e}"))?;

        let combined = format!(
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if out.status.success() || combined.contains("1073") {
            let _ = hidden_command("sc.exe")
                .args(["config", svc, "binPath=", &bin_cmd, "start=", start_mode])
                .output();
            let _ = hidden_command("sc.exe")
                .args([
                    "description",
                    svc,
                    "Headless GPIB metrology engine and embedded Web UI (port 6380).",
                ])
                .output();
            let _ = hidden_command("sc.exe")
                .args([
                    "failure",
                    svc,
                    "reset=",
                    "86400",
                    "actions=",
                    "restart/5000/restart/5000/restart/10000",
                ])
                .output();
            return Ok(format!(
                "Installed Windows Service '{svc}' ({disp}). Click 'Start Service' to launch it."
            ));
        }

        #[cfg(windows)]
        if allow_elevate && is_windows_access_denied(&combined) {
            let exe_e = spec.exe_path.display().to_string().replace('"', "`\"");
            let cfg_e = spec.config_path.display().to_string().replace('"', "`\"");
            let ps = format!(
                "$bin = '\"{exe_e}\" --run-service --web {} --config \"{cfg_e}\"'\n\
                 sc.exe create '{svc}' binPath= $bin start= {start_mode} DisplayName= '{disp}'\n\
                 sc.exe config '{svc}' binPath= $bin start= {start_mode}\n\
                 sc.exe description '{svc}' 'Headless GPIB metrology engine and embedded Web UI (port 6380).'\n\
                 sc.exe failure '{svc}' reset= 86400 actions= restart/5000/restart/5000/restart/10000\n",
                spec.web_bind.trim()
            );
            return run_windows_elevated_powershell(&ps)
                .map(|_| format!("Installed Windows Service '{svc}' via Administrator UAC."));
        }
        let _ = allow_elevate;
        Err(format!("sc.exe create failed: {}", combined.trim()))
    } else if cfg!(target_os = "linux") {
        let target = spec.systemd_target_path();
        write_systemd_unit_file(spec, &target)?;
        let unit = spec.systemd_unit_filename();
        let mut reload = Command::new("systemctl");
        if spec.linux_user_mode {
            reload.arg("--user");
        }
        let _ = reload.arg("daemon-reload").output();

        let mut enable = Command::new("systemctl");
        if spec.linux_user_mode {
            enable.arg("--user");
        }
        if spec.auto_start_on_boot {
            enable.args(["enable", "--now", unit]);
        } else {
            enable.args(["start", unit]);
        }
        let out = enable
            .output()
            .map_err(|e| format!("systemctl failed: {e}"))?;
        if out.status.success() {
            Ok(format!(
                "Installed & started systemd unit '{}' at {}.",
                unit,
                target.display()
            ))
        } else {
            Err(format!(
                "Wrote {}, but systemctl returned: {}",
                target.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    } else if cfg!(target_os = "macos") {
        let plist = spec.launchd_target_path();
        write_macos_launchd_plist_file(spec, &plist)?;
        let _ = Command::new("/bin/launchctl")
            .args(["unload", &plist.display().to_string()])
            .output();
        let out = Command::new("/bin/launchctl")
            .args(["load", "-w", &plist.display().to_string()])
            .output()
            .map_err(|e| format!("launchctl failed: {e}"))?;
        if out.status.success() {
            Ok(format!(
                "Installed & loaded macOS LaunchAgent '{}' at {}.",
                spec.launchd_label(),
                plist.display()
            ))
        } else {
            Err(format!(
                "Wrote {}, but launchctl load returned: {}",
                plist.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    } else {
        Err("Native service installation requires Windows, Linux, or macOS.".into())
    }
}

pub fn control_os_service(
    spec: &ServiceInstallSpec,
    action: &str, // "start" | "stop" | "restart" | "uninstall"
    allow_elevate: bool,
) -> Result<String, String> {
    if cfg!(windows) {
        let svc = spec.windows_service_name();
        let run_sc = |args: &[&str]| -> Result<std::process::Output, String> {
            hidden_command("sc.exe")
                .args(args)
                .output()
                .map_err(|e| format!("sc.exe error: {e}"))
        };
        let out = match action {
            "start" => run_sc(&["start", svc])?,
            "stop" => run_sc(&["stop", svc])?,
            "restart" => {
                let _ = run_sc(&["stop", svc]);
                std::thread::sleep(std::time::Duration::from_millis(900));
                run_sc(&["start", svc])?
            }
            "uninstall" => {
                let _ = run_sc(&["stop", svc]);
                std::thread::sleep(std::time::Duration::from_millis(700));
                run_sc(&["delete", svc])?
            }
            _ => return Err(format!("Unknown service action '{action}'")),
        };
        let combined = format!(
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if out.status.success()
            || (action == "stop" && combined.contains("1062"))
            || (action == "start" && combined.contains("1056"))
        {
            return Ok(format!("Windows Service '{svc}': {action} succeeded."));
        }
        #[cfg(windows)]
        if allow_elevate && is_windows_access_denied(&combined) {
            let ps = match action {
                "start" => format!("sc.exe start '{svc}'"),
                "stop" => format!("sc.exe stop '{svc}'"),
                "restart" => format!(
                    "sc.exe stop '{svc}'; Start-Sleep -Milliseconds 1200; sc.exe start '{svc}'"
                ),
                "uninstall" => format!(
                    "sc.exe stop '{svc}'; Start-Sleep -Milliseconds 900; sc.exe delete '{svc}'"
                ),
                _ => String::new(),
            };
            return run_windows_elevated_powershell(&ps)
                .map(|_| format!("Windows Service '{svc}': {action} completed via UAC."));
        }
        let _ = allow_elevate;
        Err(format!("sc.exe {action} failed: {}", combined.trim()))
    } else if cfg!(target_os = "linux") {
        let unit = spec.systemd_unit_filename();
        let mut cmd = Command::new("systemctl");
        if spec.linux_user_mode {
            cmd.arg("--user");
        }
        match action {
            "start" | "stop" | "restart" => {
                cmd.args([action, unit]);
            }
            "uninstall" => {
                cmd.args(["disable", "--now", unit]);
            }
            _ => return Err(format!("Unknown service action '{action}'")),
        }
        let out = cmd.output().map_err(|e| format!("systemctl error: {e}"))?;
        if action == "uninstall" {
            let unit_path = spec.systemd_target_path();
            let _ = std::fs::remove_file(&unit_path);
            let mut rl = Command::new("systemctl");
            if spec.linux_user_mode {
                rl.arg("--user");
            }
            let _ = rl.arg("daemon-reload").output();
        }
        if out.status.success() {
            Ok(format!("systemd '{unit}': {action} succeeded."))
        } else {
            Err(format!(
                "systemctl {action} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    } else if cfg!(target_os = "macos") {
        let label = spec.launchd_label();
        let plist = spec.launchd_target_path();
        let plist_s = plist.display().to_string();
        let out = match action {
            "start" => {
                if plist.exists() {
                    let _ = Command::new("/bin/launchctl")
                        .args(["load", "-w", &plist_s])
                        .output();
                }
                Command::new("/bin/launchctl")
                    .args(["start", label])
                    .output()
                    .map_err(|e| format!("launchctl error: {e}"))?
            }
            "stop" => Command::new("/bin/launchctl")
                .args(["stop", label])
                .output()
                .map_err(|e| format!("launchctl error: {e}"))?,
            "restart" => {
                let _ = Command::new("/bin/launchctl")
                    .args(["stop", label])
                    .output();
                std::thread::sleep(std::time::Duration::from_millis(600));
                Command::new("/bin/launchctl")
                    .args(["start", label])
                    .output()
                    .map_err(|e| format!("launchctl error: {e}"))?
            }
            "uninstall" => {
                let r = Command::new("/bin/launchctl")
                    .args(["unload", "-w", &plist_s])
                    .output()
                    .map_err(|e| format!("launchctl error: {e}"))?;
                let _ = std::fs::remove_file(&plist);
                r
            }
            _ => return Err(format!("Unknown service action '{action}'")),
        };
        if out.status.success() || action == "uninstall" {
            Ok(format!("macOS LaunchAgent '{label}': {action} succeeded."))
        } else {
            Err(format!(
                "launchctl {action} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    } else {
        Err("Unsupported OS for native service control.".into())
    }
}

// ============================================================================
// Native Windows Service (`SCM` / `advapi32.dll`) Dispatcher (`--run-service`)
// ============================================================================

#[cfg(windows)]
mod win_scm {
    use super::*;
    use std::ffi::c_void;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    };

    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x0000_0010;
    const SERVICE_START_PENDING: u32 = 0x0000_0002;
    const SERVICE_STOP_PENDING: u32 = 0x0000_0003;
    const SERVICE_RUNNING: u32 = 0x0000_0004;
    const SERVICE_STOPPED: u32 = 0x0000_0001;
    const SERVICE_ACCEPT_STOP: u32 = 0x0000_0001;
    const SERVICE_ACCEPT_SHUTDOWN: u32 = 0x0000_0004;
    const SERVICE_CONTROL_STOP: u32 = 0x0000_0001;
    const SERVICE_CONTROL_INTERROGATE: u32 = 0x0000_0004;
    const SERVICE_CONTROL_SHUTDOWN: u32 = 0x0000_0005;
    const NO_ERROR: u32 = 0;

    type ServiceStatusHandle = *mut c_void;
    type LphandlerFunctionEx = unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32;
    type LpServiceMainFunctionW = unsafe extern "system" fn(u32, *mut *mut u16);

    #[repr(C)]
    struct ServiceTableEntryW {
        service_name: *const u16,
        service_proc: Option<LpServiceMainFunctionW>,
    }

    #[repr(C)]
    struct ServiceStatus {
        service_type: u32,
        current_state: u32,
        controls_accepted: u32,
        win32_exit_code: u32,
        service_specific_exit_code: u32,
        check_point: u32,
        wait_hint: u32,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn StartServiceCtrlDispatcherW(lp_service_start_table: *const ServiceTableEntryW) -> i32;
        fn RegisterServiceCtrlHandlerExW(
            lp_service_name: *const u16,
            lp_handler_proc: LphandlerFunctionEx,
            lp_context: *mut c_void,
        ) -> ServiceStatusHandle;
        fn SetServiceStatus(
            h_service_status: ServiceStatusHandle,
            lp_service_status: *mut ServiceStatus,
        ) -> i32;
    }

    struct ScmRuntimeArgs {
        flavor: AppFlavor,
        svc_name_wide: Vec<u16>,
        web_bind: Option<String>,
        start_in_sim: bool,
        fresh_session: bool,
        store_path: PathBuf,
        stop_flag: std::sync::Arc<AtomicBool>,
    }

    static SCM_ARGS: OnceLock<ScmRuntimeArgs> = OnceLock::new();
    static mut SCM_HANDLE: ServiceStatusHandle = std::ptr::null_mut();

    unsafe fn set_scm_state(state: u32, controls: u32, wait_hint_ms: u32) {
        if SCM_HANDLE.is_null() {
            return;
        }
        let mut st = ServiceStatus {
            service_type: SERVICE_WIN32_OWN_PROCESS,
            current_state: state,
            controls_accepted: controls,
            win32_exit_code: NO_ERROR,
            service_specific_exit_code: 0,
            check_point: 0,
            wait_hint: wait_hint_ms,
        };
        let _ = SetServiceStatus(SCM_HANDLE, &mut st);
    }

    unsafe extern "system" fn scm_control_handler(
        control: u32,
        _event_type: u32,
        _event_data: *mut c_void,
        _context: *mut c_void,
    ) -> u32 {
        match control {
            SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
                set_scm_state(SERVICE_STOP_PENDING, 0, 10_000);
                if let Some(args) = SCM_ARGS.get() {
                    args.stop_flag.store(true, Ordering::SeqCst);
                }
                NO_ERROR
            }
            SERVICE_CONTROL_INTERROGATE => NO_ERROR,
            _ => NO_ERROR,
        }
    }

    unsafe extern "system" fn scm_service_main(_argc: u32, _argv: *mut *mut u16) {
        let Some(args) = SCM_ARGS.get() else {
            return;
        };
        let handle = RegisterServiceCtrlHandlerExW(
            args.svc_name_wide.as_ptr(),
            scm_control_handler,
            std::ptr::null_mut(),
        );
        if handle.is_null() {
            return;
        }
        SCM_HANDLE = handle;
        set_scm_state(SERVICE_START_PENDING, 0, 5_000);

        // Ensure working directory is set to binary folder when SCM launches from System32
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let _ = std::env::set_current_dir(dir);
            }
        }

        set_scm_state(
            SERVICE_RUNNING,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            0,
        );

        let _ = crate::web_server::run_headless_web_daemon_until_stop(
            args.flavor,
            args.web_bind.clone(),
            args.start_in_sim,
            args.fresh_session,
            args.store_path.clone(),
            args.stop_flag.clone(),
        );

        set_scm_state(SERVICE_STOPPED, 0, 0);
    }

    pub fn dispatch_windows_service(
        flavor: AppFlavor,
        web_bind: Option<String>,
        start_in_sim: bool,
        fresh_session: bool,
        store_path: PathBuf,
    ) -> Result<(), String> {
        let svc_name = match flavor {
            AppFlavor::Calibration => "PandoraCalibrationService",
            AppFlavor::Cal57xx => "Pandora57xxService",
            AppFlavor::Study3458a => "Pandora3458aService",
            AppFlavor::Datron4708 => "PandoraDatronService",
        };
        let mut wide: Vec<u16> = svc_name.encode_utf16().collect();
        wide.push(0);

        let _ = SCM_ARGS.set(ScmRuntimeArgs {
            flavor,
            svc_name_wide: wide,
            web_bind,
            start_in_sim,
            fresh_session,
            store_path,
            stop_flag: std::sync::Arc::new(AtomicBool::new(false)),
        });

        let name_ptr = SCM_ARGS.get().unwrap().svc_name_wide.as_ptr();
        let table = [
            ServiceTableEntryW {
                service_name: name_ptr,
                service_proc: Some(scm_service_main),
            },
            ServiceTableEntryW {
                service_name: std::ptr::null(),
                service_proc: None,
            },
        ];

        let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
        if ok == 0 {
            Err("StartServiceCtrlDispatcherW failed — '--run-service' must be invoked by the Windows Service Control Manager (use '--headless' for interactive console daemon).".to_string())
        } else {
            Ok(())
        }
    }
}

pub fn run_os_service_dispatcher(
    flavor: AppFlavor,
    web_bind: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        win_scm::dispatch_windows_service(flavor, web_bind, start_in_sim, fresh_session, store_path)
    }
    #[cfg(not(windows))]
    {
        crate::web_server::run_headless_web_daemon(
            flavor,
            web_bind,
            start_in_sim,
            fresh_session,
            store_path,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_systemd_units_and_windows_scripts_for_both_tools() {
        for flavor in [AppFlavor::Cal57xx, AppFlavor::Study3458a] {
            let mut spec = ServiceInstallSpec::default_for(
                flavor,
                Some(Path::new("/etc/cal5700/test.local.json")),
                "0.0.0.0:6380",
            );
            spec.linux_user_mode = false;
            spec.linux_run_as_user = "lab".into();

            let unit = generate_systemd_unit(&spec);
            assert!(unit.contains("[Unit]"));
            assert!(unit.contains("[Service]"));
            assert!(unit.contains("[Install]"));
            assert!(unit.contains("--headless --web 0.0.0.0:6380"));
            assert!(unit.contains("User=lab"));
            assert!(unit.contains("WantedBy=multi-user.target"));

            let ps1 = generate_windows_service_ps1(&spec);
            assert!(ps1.contains(spec.windows_service_name()));
            assert!(ps1.contains("--run-service --web 0.0.0.0:6380"));
            let plist = generate_macos_launchd_plist(&spec);
            assert!(plist.contains(spec.launchd_label()));
            assert!(plist.contains("<string>--headless</string>"));
            assert!(validate_service_spec(&spec).is_ok());
        }
    }

    #[test]
    fn service_spec_validates_socket_addr_and_rejects_injection() {
        let mut spec = ServiceInstallSpec::default_for(
            AppFlavor::Cal57xx,
            Some(Path::new("/etc/cal5700/test.local.json")),
            "127.0.0.1:6380",
        );
        spec.linux_user_mode = false;
        spec.linux_run_as_user = "lab_user-1".into();
        assert!(validate_service_spec(&spec).is_ok());

        // Malformed SocketAddr rejected
        let mut bad_bind = spec.clone();
        bad_bind.web_bind = "not-a-socket-addr".into();
        assert!(validate_service_spec(&bad_bind).is_err());

        // Injection characters in paths rejected
        for bad_str in [
            "/tmp/a;rm -rf /",
            "/tmp/a|cat",
            "/tmp/a&whoami",
            "/tmp/a`id`",
            "/tmp/a\"quote",
            "/tmp/a'quote",
            "/tmp/a\nExecStart=/bin/sh",
        ] {
            let mut bad_exe = spec.clone();
            bad_exe.exe_path = PathBuf::from(bad_str);
            assert!(validate_service_spec(&bad_exe).is_err());
        }

        // Invalid Linux username rejected
        let mut bad_user = spec.clone();
        bad_user.linux_run_as_user = "Root".into();
        assert!(validate_service_spec(&bad_user).is_err());

        // Access-denied detection must not false-positive on "5" in port/error numbers
        assert!(is_windows_access_denied(
            "[SC] OpenSCManager FAILED 5:\nAccess is denied."
        ));
        assert!(is_windows_access_denied("ERROR_ACCESS_DENIED"));
        assert!(is_windows_access_denied("os error 5"));
        assert!(!is_windows_access_denied("error 1056 on port 5700"));

        // UTF-16LE Base64 encoding check
        assert_eq!(encode_powershell_utf16le_base64("hi"), "aABpAA==");

        // Cross-platform command builder preserves requested executable name
        assert_eq!(hidden_command("sc.exe").get_program(), "sc.exe");
    }

    #[test]
    fn service_install_refuses_lan_bind_without_custom_pin() {
        let tmp_dir =
            std::env::temp_dir().join(format!("pandora_svc_pin_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let cfg_path = tmp_dir.join("svc_test.local.json");
        let _ = std::fs::remove_file(&cfg_path);

        // 1. Default LAN bind (0.0.0.0:6380) with no config / factory default PIN is refused
        let lan_spec =
            ServiceInstallSpec::default_for(AppFlavor::Study3458a, Some(&cfg_path), "0.0.0.0:6380");
        let err = validate_service_install_security(&lan_spec)
            .expect_err("LAN service install without custom PIN must be refused");
        assert!(
            err.contains("custom PIN") && err.contains("0.0.0.0:6380"),
            "unexpected error: {err}"
        );
        assert!(
            install_os_service(&lan_spec, false).is_err(),
            "install_os_service must refuse LAN bind without custom PIN before invoking OS tools"
        );

        // 2. Loopback bind without custom PIN is allowed
        let local_spec = ServiceInstallSpec::default_for(
            AppFlavor::Study3458a,
            Some(&cfg_path),
            "127.0.0.1:6380",
        );
        assert!(validate_service_install_security(&local_spec).is_ok());

        // 3. LAN bind with a custom PIN saved in config_path is allowed
        let mut store =
            crate::presets::UserProfilesStore::load_for_flavor(&cfg_path, AppFlavor::Study3458a);
        let mut app = crate::app::Cal5700App::new_for_flavor(
            AppFlavor::Study3458a,
            pandora_core::EngineChannels::dummy().0,
            true,
        );
        app.web_security.set_pin("7391");
        store.last_session = Some(app.build_snapshot_for_store());
        store.save_to(&cfg_path).expect("save custom PIN config");

        assert!(validate_service_install_security(&lan_spec).is_ok());

        let _ = std::fs::remove_file(&cfg_path);
        let _ = std::fs::remove_dir(&tmp_dir);
    }
}
