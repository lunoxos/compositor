use super::{
    ClipboardData, MAX_CLIPBOARD_TYPES, PASSWORD_HINT_MIME, capturable_mime_types, should_persist,
};

fn mimes(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn copied_text_and_images_are_both_kept_so_paste_works_in_any_app() {
    let offered = mimes(&["text/plain;charset=utf-8", "text/html", "image/png"]);
    assert_eq!(capturable_mime_types(&offered), offered);
}

#[test]
fn copied_passwords_from_a_password_manager_are_never_kept() {
    assert!(!should_persist(&mimes(&["text/plain", PASSWORD_HINT_MIME])));
    assert!(should_persist(&mimes(&["text/plain", "text/html"])));
}

#[test]
fn x11_bookkeeping_targets_are_not_treated_as_clipboard_content() {
    let offered = mimes(&["TARGETS", "MULTIPLE", "TIMESTAMP", "SAVE_TARGETS", "DELETE", "UTF8_STRING"]);
    assert_eq!(capturable_mime_types(&offered), mimes(&["UTF8_STRING"]));
}

#[test]
fn duplicate_and_empty_types_from_buggy_apps_are_collapsed() {
    let offered = mimes(&["text/plain", "", "text/plain", "image/png", "image/png"]);
    assert_eq!(capturable_mime_types(&offered), mimes(&["text/plain", "image/png"]));
}

#[test]
fn an_app_offering_hundreds_of_types_cannot_make_the_compositor_open_hundreds_of_pipes() {
    let offered: Vec<String> = (0..500).map(|index| format!("application/x-type-{index}")).collect();
    let kept = capturable_mime_types(&offered);
    assert_eq!(kept.len(), MAX_CLIPBOARD_TYPES);
    assert_eq!(kept[0], "application/x-type-0");
}

#[test]
fn pasting_after_the_source_app_quit_returns_the_exact_bytes_for_each_type() {
    let data = ClipboardData::new(vec![
        ("text/plain".to_string(), b"hello".to_vec()),
        ("image/png".to_string(), vec![0x89, b'P', b'N', b'G']),
    ]);
    assert_eq!(data.mime_types(), mimes(&["text/plain", "image/png"]));
    assert_eq!(data.bytes_for("text/plain").as_deref(), Some(&b"hello"[..]));
    assert_eq!(
        data.bytes_for("image/png").as_deref(),
        Some(&[0x89, b'P', b'N', b'G'][..])
    );
}

#[test]
fn pasting_a_type_that_was_never_copied_returns_nothing() {
    let data = ClipboardData::new(vec![("text/plain".to_string(), b"hello".to_vec())]);
    assert_eq!(data.bytes_for("image/png"), None);
}

#[test]
fn an_empty_copy_is_still_a_valid_clipboard_entry() {
    let data = ClipboardData::new(vec![("text/plain".to_string(), Vec::new())]);
    assert_eq!(data.bytes_for("text/plain").as_deref(), Some(&[][..]));
}

mod end_to_end {
    use crate::compositor::{
        ClientState, Lucompositor,
        test_support::{TestClient, paste, pump_all, virtual_output},
    };
    use smithay::reexports::calloop::EventLoop;

    fn focused_app(
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
    ) -> TestClient {
        let mut client = TestClient::connect(event_loop, state, ClientState::default());
        client.enable_clipboard(event_loop, state);
        let toplevel = client.create_toplevel(event_loop, state, None);
        client.attach_buffer(event_loop, state, &toplevel, 200, 100);
        client
    }

    fn quit(event_loop: &mut EventLoop<'static, Lucompositor>, state: &mut Lucompositor, client: TestClient) {
        drop(client);
        for _ in 0..8 {
            event_loop
                .dispatch(Some(std::time::Duration::from_millis(5)), state)
                .unwrap();
        }
    }

    #[test]
    fn text_copied_in_one_app_pastes_in_another() {
        let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let mut editor = focused_app(&mut event_loop, &mut state);
        editor.copy(&mut event_loop, &mut state, &["text/plain;charset=utf-8"], b"hello from the editor");

        let mut terminal = focused_app(&mut event_loop, &mut state);
        assert_eq!(
            paste(&mut event_loop, &mut state, &mut [&mut terminal, &mut editor], "text/plain;charset=utf-8")
                .as_deref(),
            Some(&b"hello from the editor"[..])
        );
    }

    #[test]
    fn a_copy_survives_the_app_it_was_copied_from_quitting() {
        let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let mut editor = focused_app(&mut event_loop, &mut state);
        editor.copy(&mut event_loop, &mut state, &["text/plain;charset=utf-8", "text/html"], b"keep me");
        let mut terminal = focused_app(&mut event_loop, &mut state);

        pump_all(&mut event_loop, &mut state, &mut [&mut editor, &mut terminal]);
        assert_eq!(state.clipboard.captured.len(), 2, "copy was not captured before the app quit");

        quit(&mut event_loop, &mut state, editor);
        terminal.pump(&mut event_loop, &mut state);

        assert_eq!(
            paste(&mut event_loop, &mut state, &mut [&mut terminal], "text/plain;charset=utf-8").as_deref(),
            Some(&b"keep me"[..])
        );
        assert!(terminal.recorder.offered_mime_types.contains(&"text/html".to_string()));
    }

    #[test]
    fn a_password_copied_from_a_password_manager_is_gone_once_the_manager_quits() {
        let (mut event_loop, mut state, _guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let mut manager = focused_app(&mut event_loop, &mut state);
        manager.copy(
            &mut event_loop,
            &mut state,
            &["text/plain;charset=utf-8", super::PASSWORD_HINT_MIME],
            b"hunter2",
        );
        let mut browser = focused_app(&mut event_loop, &mut state);

        quit(&mut event_loop, &mut state, manager);
        browser.pump(&mut event_loop, &mut state);

        assert!(browser.recorder.selection_offer.is_none());
        assert_eq!(paste(&mut event_loop, &mut state, &mut [&mut browser], "text/plain;charset=utf-8"), None);
    }
}

mod x11_bridge {
    use crate::compositor::{
        ClientState, Lucompositor,
        test_support::{TestClient, paste, pump_all, virtual_output},
    };
    use smithay::reexports::calloop::EventLoop;
    use std::{
        io::Write,
        process::{Child, Command, Stdio},
        time::{Duration, Instant},
    };

    fn dispatch_until(
        event_loop: &mut EventLoop<'static, Lucompositor>,
        state: &mut Lucompositor,
        clients: &mut [&mut TestClient],
        mut done: impl FnMut(&mut Lucompositor, &mut [&mut TestClient]) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            event_loop.dispatch(Some(Duration::from_millis(10)), state).unwrap();
            let _ = state.display_handle.flush_clients();
            pump_all(event_loop, state, clients);
            if done(state, clients) {
                return true;
            }
        }
        false
    }

    fn with_xwayland() -> (EventLoop<'static, Lucompositor>, Lucompositor, std::sync::MutexGuard<'static, ()>, String) {
        let (mut event_loop, mut state, guard) = Lucompositor::new_for_test();
        state.attach_output(&virtual_output("eDP-1", 1920, 1080));
        let handle = event_loop.handle();
        state.start_xwayland(&handle).expect("Xwayland starts");
        assert!(
            dispatch_until(&mut event_loop, &mut state, &mut [], |state, _| state.xwm.is_some()),
            "Xwayland never became ready"
        );
        let display = state.child_environment.get("DISPLAY").unwrap().to_string();
        (event_loop, state, guard, display)
    }

    fn focused_app(event_loop: &mut EventLoop<'static, Lucompositor>, state: &mut Lucompositor) -> TestClient {
        let mut client = TestClient::connect(event_loop, state, ClientState::default());
        client.enable_clipboard(event_loop, state);
        let toplevel = client.create_toplevel(event_loop, state, None);
        client.attach_buffer(event_loop, state, &toplevel, 200, 100);
        client
    }

    fn xclip(display: &str, args: &[&str]) -> Command {
        let mut command = Command::new("xclip");
        command.env("DISPLAY", display).args(["-selection", "clipboard"]).args(args);
        command
    }

    fn stop(mut child: Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    #[ignore = "needs Xwayland and xclip: cargo test x11_bridge -- --ignored"]
    fn text_copied_in_an_x11_app_pastes_in_a_wayland_app_even_after_the_x11_app_quits() {
        let (mut event_loop, mut state, _guard, display) = with_xwayland();
        let mut wayland_app = focused_app(&mut event_loop, &mut state);

        let mut copier = xclip(&display, &["-i", "-quiet"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("xclip is installed");
        copier.stdin.take().unwrap().write_all(b"copied in X11").unwrap();

        assert!(
            dispatch_until(&mut event_loop, &mut state, &mut [&mut wayland_app], |_, clients| {
                clients[0].recorder.selection_offer.is_some()
            }),
            "the Wayland app never saw the X11 copy"
        );
        let mut pasted = None;
        dispatch_until(&mut event_loop, &mut state, &mut [&mut wayland_app], |state, _| {
            state.clipboard.captured.iter().any(|(_, bytes)| !bytes.is_empty())
        });
        if let Some(bytes) = paste(&mut event_loop, &mut state, &mut [&mut wayland_app], "text/plain;charset=utf-8") {
            pasted = Some(bytes);
        }
        assert_eq!(pasted.as_deref(), Some(&b"copied in X11"[..]));

        stop(copier);
        dispatch_until(&mut event_loop, &mut state, &mut [&mut wayland_app], |state, _| {
            state.clipboard.owner == crate::wayland::clipboard::ClipboardOwner::Compositor
        });
        assert_eq!(
            paste(&mut event_loop, &mut state, &mut [&mut wayland_app], "text/plain;charset=utf-8").as_deref(),
            Some(&b"copied in X11"[..])
        );
    }

    #[test]
    #[ignore = "needs Xwayland and xclip: cargo test x11_bridge -- --ignored"]
    fn a_vm_clipboard_agent_on_x11_sees_copies_from_a_focused_wayland_app() {
        let (mut event_loop, mut state, _guard, display) = with_xwayland();
        let mut wayland_app = focused_app(&mut event_loop, &mut state);
        wayland_app.copy(&mut event_loop, &mut state, &["text/plain;charset=utf-8"], b"copied in Wayland");
        assert!(state.space.elements().all(|window| window.x11_surface().is_none()));

        let mut reader = xclip(&display, &["-o", "-t", "UTF8_STRING"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("xclip is installed");
        let mut finished = false;
        dispatch_until(&mut event_loop, &mut state, &mut [&mut wayland_app], |_, _| {
            finished = matches!(reader.try_wait(), Ok(Some(_)));
            finished
        });
        let output = reader.wait_with_output().unwrap();
        assert!(finished, "xclip never finished reading the clipboard");
        assert_eq!(output.stdout, b"copied in Wayland");
    }

    #[test]
    #[ignore = "needs Xwayland: cargo test x11_bridge -- --ignored"]
    fn x11_clipboard_agents_are_told_immediately_when_a_wayland_app_copies() {
        use smithay::reexports::x11rb::{
            self,
            connection::Connection,
            protocol::{
                Event,
                xfixes::{self, ConnectionExt as _},
                xproto::ConnectionExt as _,
            },
        };

        let (mut event_loop, mut state, _guard, display) = with_xwayland();
        let (agent, screen) = x11rb::connect(Some(&display)).expect("connect to Xwayland");
        let root = agent.setup().roots[screen].root;
        agent.xfixes_query_version(5, 0).unwrap().reply().unwrap();
        let clipboard = agent.intern_atom(false, b"CLIPBOARD").unwrap().reply().unwrap().atom;
        agent
            .xfixes_select_selection_input(root, clipboard, xfixes::SelectionEventMask::SET_SELECTION_OWNER)
            .unwrap();
        agent.flush().unwrap();

        let mut wayland_app = focused_app(&mut event_loop, &mut state);
        wayland_app.copy(&mut event_loop, &mut state, &["text/plain;charset=utf-8"], b"copied in Wayland");

        let mut notified = false;
        dispatch_until(&mut event_loop, &mut state, &mut [&mut wayland_app], |_, _| {
            while let Ok(Some(event)) = agent.poll_for_event() {
                if let Event::XfixesSelectionNotify(event) = event
                    && event.selection == clipboard
                {
                    notified = true;
                }
            }
            notified
        });
        assert!(notified, "the X11 side was never told that the clipboard changed");
    }
}
