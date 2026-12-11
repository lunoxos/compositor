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

mod screenshot {
    use std::{
        fs::OpenOptions,
        os::fd::AsFd,
        time::{Duration, Instant},
    };
    use wayland_client::{
        Connection, Dispatch, QueueHandle, WEnum,
        protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
    };
    use wayland_protocols::ext::{
        image_capture_source::v1::client::{
            ext_image_capture_source_v1, ext_output_image_capture_source_manager_v1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1,
            ext_image_copy_capture_session_v1,
        },
    };

    #[derive(Default)]
    struct Capture {
        globals: Vec<(u32, String, u32)>,
        size: Option<(u32, u32)>,
        formats: Vec<wl_shm::Format>,
        constraints_done: bool,
        ready: bool,
        failed: Option<String>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Capture {
        fn event(state: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = event {
                state.globals.push((name, interface, version));
            }
        }
    }

    impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, ()> for Capture {
        fn event(state: &mut Self, _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, event: ext_image_copy_capture_session_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => state.size = Some((width, height)),
                ext_image_copy_capture_session_v1::Event::ShmFormat { format: WEnum::Value(format) } => state.formats.push(format),
                ext_image_copy_capture_session_v1::Event::Done => state.constraints_done = true,
                ext_image_copy_capture_session_v1::Event::Stopped => state.failed = Some("session stopped".into()),
                _ => {}
            }
        }
    }

    impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, ()> for Capture {
        fn event(state: &mut Self, _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, event: ext_image_copy_capture_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                ext_image_copy_capture_frame_v1::Event::Ready => state.ready = true,
                ext_image_copy_capture_frame_v1::Event::Failed { reason } => state.failed = Some(format!("{reason:?}")),
                _ => {}
            }
        }
    }

    macro_rules! ignore_events {
        ($($interface:ty),*) => {$(
            impl Dispatch<$interface, ()> for Capture {
                fn event(_: &mut Self, _: &$interface, _: <$interface as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
            }
        )*};
    }

    ignore_events!(
        wl_output::WlOutput,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_buffer::WlBuffer,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1
    );

    #[test]
    #[ignore = "needs a running Lunox session: cargo test --test live_session screenshot -- --ignored"]
    fn a_screenshot_tool_captures_the_whole_screen_with_real_pixels() {
        let connection = Connection::connect_to_env().expect("WAYLAND_DISPLAY points at Lunox");
        let mut queue = connection.new_event_queue::<Capture>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let mut state = Capture::default();
        queue.roundtrip(&mut state).unwrap();
        let bind = |interface: &str, version: u32| {
            let (name, _, available) = state
                .globals
                .iter()
                .find(|(_, candidate, _)| candidate == interface)
                .unwrap_or_else(|| panic!("{interface} is not advertised"));
            (*name, (*available).min(version))
        };
        let (name, version) = bind("wl_output", 4);
        let output: wl_output::WlOutput = registry.bind(name, version, &qh, ());
        let (name, version) = bind("wl_shm", 1);
        let shm: wl_shm::WlShm = registry.bind(name, version, &qh, ());
        let (name, version) = bind("ext_output_image_capture_source_manager_v1", 1);
        let sources: ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 =
            registry.bind(name, version, &qh, ());
        let (name, version) = bind("ext_image_copy_capture_manager_v1", 1);
        let capture: ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1 =
            registry.bind(name, version, &qh, ());

        let source = sources.create_source(&output, &qh, ());
        let session = capture.create_session(
            &source,
            ext_image_copy_capture_manager_v1::Options::PaintCursors,
            &qh,
            (),
        );
        while !state.constraints_done && state.failed.is_none() {
            queue.blocking_dispatch(&mut state).unwrap();
        }
        let (width, height) = state.size.expect("buffer size");
        assert!(state.formats.contains(&wl_shm::Format::Xrgb8888));
        let stride = width * 4;
        let path = std::env::temp_dir().join(format!("lunox-screenshot-{}", std::process::id()));
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        file.set_len((stride * height) as u64).unwrap();
        let pool = shm.create_pool(file.as_fd(), (stride * height) as i32, &qh, ());
        let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, wl_shm::Format::Xrgb8888, &qh, ());

        let frame = session.create_frame(&qh, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !state.ready && state.failed.is_none() && Instant::now() < deadline {
            queue.blocking_dispatch(&mut state).unwrap();
        }
        assert_eq!(state.failed, None);
        assert!(state.ready, "the frame never became ready");

        let pixels = std::fs::read(&path).unwrap();
        let first = &pixels[0..4];
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[..3] != first[..3]), "the screenshot is a single flat color");
        if let Ok(keep) = std::env::var("LUNOX_KEEP_SCREENSHOT") {
            let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
            for pixel in pixels.chunks_exact(4) {
                ppm.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            }
            std::fs::write(keep, ppm).unwrap();
        }
        let _ = std::fs::remove_file(&path);
    }
}
