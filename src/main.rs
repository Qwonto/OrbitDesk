#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod folder;
mod project_profile;
mod providers;
mod scheduler;
mod server;

use std::io;

fn main() {
    if let Err(error) = launch() {
        let message = format!("Не удалось запустить Orbit Desk: {error}");
        #[cfg(windows)]
        win::notice(&message);
        eprintln!("{message}");
        std::process::exit(1);
    }
}

fn launch() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut open = true;
    let mut port = 0u16;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-browser" => open = false,
            "--port" => {
                port = args.next().and_then(|s| s.parse().ok()).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--port требует номер порта 0–65535",
                    )
                })?;
            }
            "--help" | "-h" => {
                println!("orbit-desk [--no-browser] [--port PORT]\n127.0.0.1 only; automatic port by default.");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("Orbit Desk {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Неизвестный параметр. См. --help.",
                ))
            }
        }
    }

    let server = server::Server::new(port)?;
    let url = server.url();
    println!("{url}");
    use std::io::Write;
    let _ = io::stdout().flush();
    if open && !open_browser(&url) {
        let message = format!("Откройте в браузере: {url}");
        eprintln!("{message}");
        #[cfg(windows)]
        win::notice(&message);
    }
    server.serve()
}

#[cfg(windows)]
fn open_browser(url: &str) -> bool {
    let edge = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|dir| dir.join(r"Microsoft\Edge\Application\msedge.exe"))
        .find(|path| path.is_file());
    if let Some(edge) = edge {
        if let Ok(mut child) = std::process::Command::new(edge)
            .arg(format!("--app={url}"))
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return true;
        }
    }
    win::open(url)
}

#[cfg(not(windows))]
fn open_browser(url: &str) -> bool {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url)
        .spawn()
        .map(|mut child| {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        })
        .is_ok()
}

// The URL is built from a loopback SocketAddr, never from request data.
// No shell, command processor, or PowerShell is involved.
#[cfg(windows)]
mod win {
    use std::ptr::null;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            args: *const u16,
            cwd: *const u16,
            show: i32,
        ) -> isize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    pub(super) fn open(url: &str) -> bool {
        let url = wide(url);
        let verb = wide("open");
        // SAFETY: NUL-terminated buffers are live for this synchronous Windows call.
        unsafe { ShellExecuteW(0, verb.as_ptr(), url.as_ptr(), null(), null(), 1) > 32 }
    }
    pub(super) fn notice(message: &str) {
        let title = wide("Orbit Desk");
        let text = wide(message);
        // SAFETY: both UTF-16 buffers are NUL-terminated and outlive the call.
        unsafe {
            MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x40);
        }
    }
}
