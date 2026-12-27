// Release builds on Windows are GUI-subsystem executables (no console window).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod changelog;
mod cli;
mod startup;
mod whats_new;

use std::process::ExitCode;

use tachyon_platform::{Instance, Listener};

use crate::cli::{Cli, Command};

/// Name of the single-instance channel. `TACHYON_INSTANCE_ID` overrides it
/// so benchmarks and tests do not talk to the user's running instance.
pub(crate) fn instance_id() -> String {
    std::env::var("TACHYON_INSTANCE_ID").unwrap_or_else(|_| "tachyon".to_owned())
}

/// Whether this process is the user's own instance (no `TACHYON_INSTANCE_ID` override), as
/// opposed to a private one a benchmark or a test spun up under its own instance id. The Windows
/// jump list is scoped to the whole app (its AppUserModelID), not to one instance's recent-files
/// list the way `RecentFiles` itself is (see `app::run`'s `RecentFilesOs`), so a private instance
/// updating it would overwrite the real jump list with its own, usually empty or throwaway,
/// recent files.
pub(crate) fn is_default_instance() -> bool {
    std::env::var_os("TACHYON_INSTANCE_ID").is_none()
}

fn install_crash_log_hook() {
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic>");
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_owned());
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = format!(
            "[unix={ts}] tachyon {} panicked on thread '{thread_name}' at {location}: {payload}\n",
            env!("CARGO_PKG_VERSION")
        );
        eprint!("{entry}");
        let dir = tachyon_platform::state_dir().unwrap_or_else(std::env::temp_dir);
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(dir.join("crash.log"))
        {
            let _ = file.write_all(entry.as_bytes());
        }
    }));
}

fn main() -> ExitCode {
    install_crash_log_hook();
    let startup = startup::Startup::begin();
    let command = cli::parse(std::env::args_os().skip(1));
    if !matches!(command, Ok(Command::Run(ref cli)) if !cli.quit) {
        // Only command-line output follows; make it visible when started from a console.
        tachyon_platform::attach_parent_console();
    }
    let cli = match command {
        Ok(Command::Run(cli)) if cli.quit => return quit_running_instance(&cli),
        Ok(Command::Run(cli)) => cli,
        Ok(Command::Status) => return status(),
        Ok(Command::Autostart(enabled)) => return autostart(enabled),
        Ok(Command::DesktopEntry(enabled)) => return desktop_entry(enabled),
        Ok(Command::Help) => {
            print!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("tachyon {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("tachyon: {e}\n\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };

    let listener = if cli.new_instance {
        None
    } else {
        match claim_instance(&cli) {
            Claim::Forwarded => return ExitCode::SUCCESS,
            Claim::Primary(listener) => Some(listener),
            Claim::Standalone => None,
        }
    };

    // Without a display GPUI falls back to a headless platform whose windows
    // never render, so the process would hang. Forwarding above still works.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if gpui::guess_compositor() == "Headless" {
        eprintln!("tachyon: no display server (neither WAYLAND_DISPLAY nor DISPLAY is set)");
        return ExitCode::FAILURE;
    }

    app::run(cli, listener, startup);
    ExitCode::SUCCESS
}

/// `--status`: exit code 0 if an instance is running, 1 if not.
fn status() -> ExitCode {
    let running = match Instance::acquire(&instance_id()) {
        Ok(Instance::Secondary(_)) => true,
        // Claimed only to check; dropping the listener releases it at once.
        Ok(Instance::Primary(_)) => false,
        Err(e) => {
            eprintln!("tachyon: instance check failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("instance: {}", if running { "running" } else { "not running" });
    match tachyon_platform::autostart_enabled() {
        Ok(on) => println!("autostart: {}", if on { "on" } else { "off" }),
        Err(e) => println!("autostart: unknown ({e})"),
    }
    if running { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// `--quit`: forwards the request; nothing running is not an error.
fn quit_running_instance(cli: &Cli) -> ExitCode {
    let sent = match Instance::acquire(&instance_id()) {
        Ok(Instance::Secondary(client)) => cli.forward_args().and_then(|args| client.send(&args)),
        Ok(Instance::Primary(_)) => {
            println!("tachyon: no running instance");
            return ExitCode::SUCCESS;
        }
        Err(e) => Err(e),
    };
    match sent {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tachyon: could not reach the running instance: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--desktop-entry on|off`.
fn desktop_entry(enabled: bool) -> ExitCode {
    let result =
        std::env::current_exe().and_then(|exe| tachyon_platform::set_desktop_entry(&exe, enabled));
    match result {
        Ok(()) => {
            println!("tachyon: desktop entry {}", if enabled { "installed" } else { "removed" });
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tachyon: could not change the desktop entry: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--autostart on|off`.
fn autostart(enabled: bool) -> ExitCode {
    let result =
        std::env::current_exe().and_then(|exe| tachyon_platform::set_autostart(&exe, enabled));
    match result {
        Ok(()) => {
            println!("tachyon: autostart {}", if enabled { "on" } else { "off" });
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("tachyon: could not change autostart: {e}");
            ExitCode::FAILURE
        }
    }
}

enum Claim {
    Forwarded,
    Primary(Listener),
    Standalone,
}

/// Forwards this launch to a running instance if there is one. Any IPC
/// failure degrades to a standalone process instead of losing the launch.
fn claim_instance(cli: &Cli) -> Claim {
    match Instance::acquire(&instance_id()) {
        Ok(Instance::Primary(listener)) => Claim::Primary(listener),
        // A background start with nothing to open (login autostart) has
        // nothing to forward when an instance already runs.
        Ok(Instance::Secondary(_)) if cli.background && cli.opens_nothing() => Claim::Forwarded,
        Ok(Instance::Secondary(client)) => match cli.forward_args().and_then(|a| client.send(&a)) {
            Ok(()) => Claim::Forwarded,
            Err(e) => {
                eprintln!("tachyon: could not reach running instance ({e}); starting standalone");
                Claim::Standalone
            }
        },
        Err(e) => {
            eprintln!("tachyon: instance check failed ({e}); starting standalone");
            Claim::Standalone
        }
    }
}
