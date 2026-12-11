use std::{
    env, fs,
    io::{ErrorKind, Read},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const RUN_TIME: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[test]
#[ignore = "needs a running Lunox session with Xwayland: cargo test --test live_session -- --ignored"]
fn x11_app_stays_alive_for_five_seconds_under_lunox_xwayland() {
    let display = xwayland_display().unwrap_or_else(|| {
        panic!("no running Xwayland display found; start Lunox before running this test")
    });

    let mut child = match Command::new("xeyes")
        .env("DISPLAY", &display)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            panic!("xeyes is not installed; install the x11-apps package")
        }
        Err(error) => panic!("failed to start xeyes: {error}"),
    };

    let deadline = Instant::now() + RUN_TIME;
    loop {
        if let Some(status) = child.try_wait().expect("failed to poll xeyes") {
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            panic!(
                "xeyes exited before {RUN_TIME:?} on DISPLAY {display} with {status}; stderr: {stderr}"
            );
        }

        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }

        thread::sleep(POLL_INTERVAL);
    }
}

fn xwayland_display() -> Option<String> {
    let mut displays = Vec::new();

    for entry in fs::read_dir("/tmp/.X11-unix").ok()? {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(number) = name.strip_prefix('X') else {
            continue;
        };
        if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = fs::read_to_string(format!("/tmp/.X{number}-lock")) else {
            continue;
        };
        let Ok(pid) = pid.trim().parse::<u32>() else {
            continue;
        };
        if process_name(pid).as_deref() != Some("lucompositor") {
            continue;
        }
        let Ok(number) = number.parse::<u32>() else {
            continue;
        };
        displays.push((number, format!(":{number}")));
    }

    if let Some(current) = env::var("DISPLAY").ok().filter(|display| !display.is_empty()) {
        for (_, display) in &displays {
            if display == &current {
                return Some(display.clone());
            }
        }
    }

    displays.sort();
    displays.pop().map(|(_, display)| display)
}

fn process_name(pid: u32) -> Option<String> {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|name| name.trim().to_string())
}
