//! Live round trips through the X11 clipboard backend.
//!
//! Needs an X server, so it only runs when `FREMINAL_X11_TEST=1` and `DISPLAY`
//! are set; otherwise it passes after saying why it did nothing. Run it under a
//! virtual display:
//!
//! ```text
//! nix develop .#gl-pixel --command xvfb-run -a env FREMINAL_X11_TEST=1 \
//!     cargo nextest run -p freminal-clipboard --test x11_clipboard
//! ```
//!
//! It is one test, run in order, because the selections belong to the display,
//! not to the test: two tests in parallel would take them from each other.
//! Two `Clipboard::x11` instances play the writer and the reader, each with
//! its own connection, so every transfer goes through the X server.
#![cfg(all(unix, not(target_os = "macos")))]

/// Everything but the test itself is test code, so it may `expect`.
#[cfg(test)]
mod live {

    use std::os::fd::AsFd;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, SELECTION_NOTIFY_EVENT,
        SelectionNotifyEvent, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;

    use freminal_clipboard::{
        BackendKind, Clipboard, ClipboardContent, ClipboardError, MimeSupport, MimeType,
        ReadOutcome, ReadToken, SelectionKind,
    };

    /// How long a scenario waits for a read before it fails the test.
    const PATIENCE: Duration = Duration::from_secs(60);

    pub fn enabled() -> bool {
        if std::env::var("FREMINAL_X11_TEST").as_deref() != Ok("1") {
            eprintln!("skipped: set FREMINAL_X11_TEST=1 (and run under an X server) to run it");
            return false;
        }
        if std::env::var_os("DISPLAY").is_none() {
            eprintln!("skipped: DISPLAY is not set");
            return false;
        }
        true
    }

    fn mime(name: &str) -> MimeType {
        MimeType::new(name).expect("valid mime type")
    }

    /// A count of the wakes the clipboards have made, with a signal for each.
    /// Every clipboard of the scenario shares it, so a wait for one read is
    /// woken by any, and checks its own token.
    struct Wakes {
        count: Mutex<u64>,
        woken: Condvar,
    }

    static WAKES: Wakes = Wakes {
        count: Mutex::new(0),
        woken: Condvar::new(),
    };

    impl Wakes {
        fn wake(&self) {
            *self.count.lock().unwrap_or_else(PoisonError::into_inner) += 1;
            self.woken.notify_all();
        }

        fn seen(&self) -> u64 {
            *self.count.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// Blocks until a wake after `seen`, or `limit` passes.
        fn wait_after(&self, seen: u64, limit: Duration) {
            let guard = self.count.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = self
                .woken
                .wait_timeout_while(guard, limit, |count| *count == seen)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn clipboard() -> Clipboard {
        Clipboard::x11(Box::new(|| WAKES.wake())).expect("an X11 clipboard on $DISPLAY")
    }

    /// The next event on `conn`, or `None` when none comes by `deadline`.
    /// Waits on the connection's socket instead of polling.
    fn next_event(conn: &RustConnection, deadline: Instant) -> Option<Event> {
        loop {
            if let Some(event) = conn.poll_for_event().expect("event") {
                return Some(event);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            let mut fds = [PollFd::new(conn.stream().as_fd(), PollFlags::POLLIN)];
            let wait = PollTimeout::try_from(left).unwrap_or(PollTimeout::MAX);
            poll(&mut fds, wait).expect("poll the X connection");
        }
    }

    /// A pattern whose every window of 251 bytes differs, so a dropped, repeated
    /// or reordered piece of a series shows up as a mismatch.
    fn pattern(len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| u8::try_from(index % 251).expect("below 251"))
            .collect()
    }

    fn content(entries: &[(&str, Vec<u8>)], aliases: &[(&str, &str)]) -> ClipboardContent {
        ClipboardContent {
            entries: entries
                .iter()
                .map(|(name, data)| (mime(name), Arc::from(data.as_slice())))
                .collect(),
            aliases: aliases
                .iter()
                .map(|(alias, target)| (mime(alias), mime(target)))
                .collect(),
        }
    }

    /// Reads happen on threads; this waits for the one with `token`.
    fn finish(clipboard: &mut Clipboard, token: ReadToken) -> ReadOutcome {
        let deadline = Instant::now() + PATIENCE;
        loop {
            // Read before looking, so a wake that lands in between is seen.
            let seen = WAKES.seen();
            for done in clipboard.take_completed() {
                if done.token == token {
                    return done.outcome;
                }
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("read {token:?} never completed"));
            WAKES.wait_after(seen, left);
        }
    }

    fn read_text(clipboard: &mut Clipboard, kind: SelectionKind) -> ReadOutcome {
        clipboard.request_text(kind, ReadToken(1));
        finish(clipboard, ReadToken(1))
    }

    fn read_list(clipboard: &mut Clipboard, kind: SelectionKind) -> ReadOutcome {
        clipboard.request_mime_list(kind, ReadToken(2));
        finish(clipboard, ReadToken(2))
    }

    fn read_mime(clipboard: &mut Clipboard, kind: SelectionKind, name: &str) -> ReadOutcome {
        clipboard.request_mime(kind, &mime(name), ReadToken(3));
        finish(clipboard, ReadToken(3))
    }

    /// Repeats `read` until it gives `expected`: after another client takes a
    /// selection, the previous owner learns of it a moment later and answers from
    /// its old copy until then.
    fn eventually(
        clipboard: &mut Clipboard,
        expected: &ReadOutcome,
        read: impl Fn(&mut Clipboard) -> ReadOutcome,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let got = read(clipboard);
            if &got == expected {
                return;
            }
            // Each attempt is a full round trip to the other client, which is
            // all the pacing the retry needs.
            assert!(
                Instant::now() < deadline,
                "never saw {expected:?}, last saw {got:?}"
            );
        }
    }

    fn listed(outcome: ReadOutcome) -> Vec<String> {
        match outcome {
            ReadOutcome::MimeList(types) => types.iter().map(|t| t.as_str().to_owned()).collect(),
            other => panic!("not a list: {other:?}"),
        }
    }

    fn bytes_in(outcome: ReadOutcome, context: &str) -> Arc<[u8]> {
        match outcome {
            ReadOutcome::Bytes(bytes) => bytes,
            other => panic!("not bytes ({context}): {other:?}"),
        }
    }

    /// The cap on a read, as `freminal-clipboard` documents it.
    const CAP: usize = 64 * 1024 * 1024;

    type Pair<'a> = (&'a mut Clipboard, &'a mut Clipboard);

    fn facade_and_empty_selections((writer, reader): Pair<'_>) {
        assert_eq!(writer.backend(), BackendKind::X11);
        assert!(writer.supports(SelectionKind::Clipboard));
        assert!(writer.supports(SelectionKind::Primary));
        assert_eq!(
            writer.mime_support(SelectionKind::Clipboard),
            MimeSupport::AnyMime
        );
        writer.dispatch();
        for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
            assert_eq!(read_text(reader, kind), ReadOutcome::Empty, "{kind:?}");
            assert!(listed(read_list(reader, kind)).is_empty(), "{kind:?}");
            assert_eq!(
                read_mime(reader, kind, "image/png"),
                ReadOutcome::Empty,
                "{kind:?}"
            );
        }
    }

    fn text_on_both_selections((writer, reader): Pair<'_>) {
        for kind in [SelectionKind::Clipboard, SelectionKind::Primary] {
            let text = format!("hello \u{fc}n\u{ef}code {kind:?}");
            writer.set_text(kind, text.clone()).expect("copy");
            assert_eq!(
                read_text(reader, kind),
                ReadOutcome::Text(text.clone()),
                "{kind:?}"
            );
            // The same copy under each spelling of plain text.
            for name in ["text/plain", "UTF8_STRING", "text/plain;charset=utf-8"] {
                let got = bytes_in(read_mime(reader, kind, name), &format!("{kind:?} {name}"));
                assert_eq!(got.as_ref(), text.as_bytes(), "{kind:?} {name}");
            }
            // Folded to one `text/plain` in a listing.
            assert_eq!(listed(read_list(reader, kind)), ["text/plain"]);
        }
        // The two selections are independent.
        writer
            .set_text(SelectionKind::Primary, "primary only".to_owned())
            .expect("copy");
        assert_eq!(
            read_text(reader, SelectionKind::Primary),
            ReadOutcome::Text("primary only".to_owned())
        );
        assert_eq!(
            read_text(reader, SelectionKind::Clipboard),
            ReadOutcome::Text("hello \u{fc}n\u{ef}code Clipboard".to_owned())
        );
    }

    fn own_copy_and_ownership_moves((writer, reader): Pair<'_>) {
        // A process reads its own copy without a round trip.
        writer
            .set_text(SelectionKind::Clipboard, "mine".to_owned())
            .expect("copy");
        assert_eq!(
            read_text(writer, SelectionKind::Clipboard),
            ReadOutcome::Text("mine".to_owned())
        );
        // Ownership moves between instances.
        reader
            .set_text(SelectionKind::Clipboard, "taken".to_owned())
            .expect("copy");
        eventually(
            writer,
            &ReadOutcome::Text("taken".to_owned()),
            |clipboard| read_text(clipboard, SelectionKind::Clipboard),
        );
    }

    fn any_format_alias_and_listing((writer, reader): Pair<'_>) {
        let png = pattern(1_000);
        let mixed = content(
            &[
                ("text/plain", b"caption".to_vec()),
                ("image/png", png.clone()),
            ],
            &[("image/x-png", "image/png")],
        );
        writer
            .set_content(SelectionKind::Clipboard, &mixed)
            .expect("copy");
        // The reader held the selection until the writer took it, and learns of
        // that a moment later; it answers from its old copy until then.
        eventually(
            reader,
            &ReadOutcome::Text("caption".to_owned()),
            |clipboard| read_text(clipboard, SelectionKind::Clipboard),
        );
        for name in ["image/png", "image/x-png"] {
            let got = bytes_in(read_mime(reader, SelectionKind::Clipboard, name), name);
            assert_eq!(got.as_ref(), png.as_slice(), "{name}");
        }
        assert_eq!(
            read_mime(reader, SelectionKind::Clipboard, "text/html"),
            ReadOutcome::Empty
        );
        let names = listed(read_list(reader, SelectionKind::Clipboard));
        assert_eq!(names, ["text/plain", "image/png", "image/x-png"]);
        for protocol in ["TARGETS", "TIMESTAMP", "MULTIPLE", "SAVE_TARGETS"] {
            assert!(!names.iter().any(|name| name == protocol), "{protocol}");
        }
    }

    /// A selection too big for one property, in both directions of the series.
    fn series_transfers((writer, reader): Pair<'_>) {
        for len in [256 * 1024, 256 * 1024 + 1, 5 * 1024 * 1024 + 3] {
            let blob = pattern(len);
            writer
                .set_content(
                    SelectionKind::Clipboard,
                    &content(&[("application/octet-stream", blob.clone())], &[]),
                )
                .expect("copy");
            let got = bytes_in(
                read_mime(reader, SelectionKind::Clipboard, "application/octet-stream"),
                &len.to_string(),
            );
            assert_eq!(got.len(), blob.len(), "{len}");
            assert!(got.as_ref() == blob.as_slice(), "{len}: content differs");
        }
        let long_text: String = "line of text \u{e9}\n".repeat(200_000);
        writer
            .set_text(SelectionKind::Clipboard, long_text.clone())
            .expect("copy");
        assert_eq!(
            read_text(reader, SelectionKind::Clipboard),
            ReadOutcome::Text(long_text)
        );
    }

    /// Exactly at the cap is delivered whole; one byte past it fails.
    fn the_read_limit((writer, reader): Pair<'_>) {
        let at_cap = pattern(CAP);
        writer
            .set_content(
                SelectionKind::Clipboard,
                &content(&[("application/octet-stream", at_cap.clone())], &[]),
            )
            .expect("copy");
        let got = bytes_in(
            read_mime(reader, SelectionKind::Clipboard, "application/octet-stream"),
            "at the cap",
        );
        assert!(got.len() == CAP && got.as_ref() == at_cap.as_slice());
        let mut past = at_cap;
        past.push(7);
        writer
            .set_content(
                SelectionKind::Clipboard,
                &content(&[("application/octet-stream", past)], &[]),
            )
            .expect("copy");
        assert_eq!(
            read_mime(reader, SelectionKind::Clipboard, "application/octet-stream"),
            ReadOutcome::Failed(ClipboardError::TooLarge)
        );
    }

    /// What a stand-in clipboard manager saw when asked to save.
    struct Saved {
        data: Vec<u8>,
        listed_save_targets: bool,
    }

    /// Converts `CLIPBOARD` to `target` on the manager's own window and returns
    /// the bytes the owner wrote.
    fn manager_convert(
        conn: &RustConnection,
        window: u32,
        property: u32,
        clipboard: u32,
        target: u32,
    ) -> Vec<u8> {
        conn.delete_property(window, property).expect("delete");
        conn.convert_selection(window, clipboard, target, property, x11rb::CURRENT_TIME)
            .expect("convert");
        conn.flush().expect("flush");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match next_event(conn, deadline).expect("the copy never answered") {
                Event::SelectionNotify(done) if done.requestor == window => {
                    assert_ne!(done.property, 0, "the copy refused the manager");
                    let reply = conn
                        .get_property(true, window, property, AtomEnum::ANY, 0, 1 << 20)
                        .expect("get")
                        .reply()
                        .expect("reply");
                    return reply.value;
                }
                _ => {}
            }
        }
    }

    /// Owns `CLIPBOARD_MANAGER` on its own connection, and when asked to
    /// `SAVE_TARGETS` reads `TARGETS` and the text from the asker, as a real
    /// clipboard manager does. Returns once it has, or `None` if nobody asked.
    fn spawn_manager() -> (
        std::thread::JoinHandle<Option<Saved>>,
        std::sync::mpsc::Receiver<()>,
    ) {
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let (conn, screen) = RustConnection::connect(None).expect("connect");
            let root = conn.setup().roots[screen].root;
            let window = conn.generate_id().expect("id");
            conn.create_window(
                0,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .expect("window")
            .check()
            .expect("window");
            let atom = |name: &str| {
                conn.intern_atom(false, name.as_bytes())
                    .expect("intern")
                    .reply()
                    .expect("atom")
                    .atom
            };
            let manager = atom("CLIPBOARD_MANAGER");
            let save_targets = atom("SAVE_TARGETS");
            let clipboard = atom("CLIPBOARD");
            let targets = atom("TARGETS");
            let utf8 = atom("UTF8_STRING");
            let property = atom("MANAGER_TEST_PROPERTY");
            conn.set_selection_owner(window, manager, x11rb::CURRENT_TIME)
                .expect("own");
            conn.get_selection_owner(manager)
                .expect("owner")
                .reply()
                .expect("owner");
            ready_tx.send(()).expect("ready");
            let deadline = Instant::now() + Duration::from_secs(20);
            while let Some(event) = next_event(&conn, deadline) {
                match event {
                    Event::SelectionRequest(request) if request.target == save_targets => {
                        let listed = manager_convert(&conn, window, property, clipboard, targets);
                        let listed_save_targets = listed
                            .as_chunks::<4>()
                            .0
                            .contains(&save_targets.to_ne_bytes());
                        let data = manager_convert(&conn, window, property, clipboard, utf8);
                        let done = SelectionNotifyEvent {
                            response_type: SELECTION_NOTIFY_EVENT,
                            sequence: 0,
                            time: request.time,
                            requestor: request.requestor,
                            selection: request.selection,
                            target: request.target,
                            property: request.property,
                        };
                        conn.send_event(false, request.requestor, EventMask::NO_EVENT, done)
                            .expect("notify");
                        conn.flush().expect("flush");
                        return Some(Saved {
                            data,
                            listed_save_targets,
                        });
                    }
                    _ => {}
                }
            }
            None
        });
        (handle, ready)
    }

    /// Dropping without a manager is quick; dropping with one hands the copy
    /// over, with `SAVE_TARGETS` advertised, in bounded time.
    fn clipboard_manager_handoff(mut reader: Clipboard, mut writer: Clipboard) {
        reader
            .set_text(SelectionKind::Primary, "primary".to_owned())
            .expect("copy");
        let started = Instant::now();
        drop(reader);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "dropping with no manager running took {:?}",
            started.elapsed()
        );

        writer
            .set_text(SelectionKind::Clipboard, "survives exit".to_owned())
            .expect("copy");
        let (manager, ready) = spawn_manager();
        ready
            .recv_timeout(Duration::from_secs(10))
            .expect("manager");
        let started = Instant::now();
        drop(writer);
        let took = started.elapsed();
        let saved = manager
            .join()
            .expect("manager thread")
            .expect("asked to save");
        assert_eq!(saved.data, b"survives exit");
        assert!(saved.listed_save_targets, "SAVE_TARGETS was not advertised");
        assert!(took < Duration::from_secs(3), "the handoff took {took:?}");
    }

    /// A write of `count` names no server has seen: they carry this process's
    /// id and a batch number.
    fn fresh_names(batch: usize, count: usize) -> ClipboardContent {
        let pid = std::process::id();
        let names: Vec<String> = (0..count)
            .map(|n| format!("application/x-budget-{pid}-{batch}-{n}"))
            .collect();
        let entries: Vec<(&str, Vec<u8>)> = names
            .iter()
            .map(|name| (name.as_str(), vec![1_u8]))
            .collect();
        content(&entries, &[])
    }

    /// Fresh names past the process budget are not offered, and a write left
    /// with nothing to offer fails without taking the selection.
    fn atom_budget_bounds_new_names((writer, reader): (&mut Clipboard, &mut Clipboard)) {
        // 3 x 100 fresh names is past the budget of 256 whatever earlier
        // scenarios spent.
        let mut last = 0;
        for batch in 0..3 {
            writer
                .set_content(SelectionKind::Clipboard, &fresh_names(batch, 100))
                .expect("a write with some admitted names succeeds");
            last = listed(read_list(reader, SelectionKind::Clipboard)).len();
        }
        assert!(last < 100, "the last write offered {last} fresh names");
        // The budget is spent: more fresh names have nowhere to go.
        assert_eq!(
            writer.set_content(SelectionKind::Clipboard, &fresh_names(9, 5)),
            Err(ClipboardError::NotRepresentable)
        );
        // A name the server already knows still works, and so does text.
        writer
            .set_content(SelectionKind::Clipboard, &fresh_names(0, 100))
            .expect("names the server knows are free");
        writer
            .set_text(SelectionKind::Clipboard, "still works".to_owned())
            .expect("text is exempt");
    }

    /// Eight types read one after another, each asked for when the one before
    /// is answered (how the terminal's GUI reads several types): all eight
    /// arrive. Reading them all at once would fail every read past the
    /// backend's concurrent-read limit, so the GUI never does.
    fn many_types_read_in_turn((writer, reader): Pair<'_>) {
        let names: Vec<String> = (0..8).map(|n| format!("application/x-turn-{n}")).collect();
        let entries: Vec<(&str, Vec<u8>)> = names
            .iter()
            .enumerate()
            .map(|(n, name)| (name.as_str(), pattern(100 + n)))
            .collect();
        writer
            .set_content(SelectionKind::Clipboard, &content(&entries, &[]))
            .expect("copy");
        for (n, name) in names.iter().enumerate() {
            let got = bytes_in(read_mime(reader, SelectionKind::Clipboard, name), name);
            assert_eq!(got.as_ref(), pattern(100 + n).as_slice(), "{name}");
        }
    }

    pub fn run() {
        let mut writer = clipboard();
        let mut reader = clipboard();
        facade_and_empty_selections((&mut writer, &mut reader));
        text_on_both_selections((&mut writer, &mut reader));
        own_copy_and_ownership_moves((&mut writer, &mut reader));
        any_format_alias_and_listing((&mut writer, &mut reader));
        series_transfers((&mut writer, &mut reader));
        many_types_read_in_turn((&mut writer, &mut reader));
        the_read_limit((&mut writer, &mut reader));
        atom_budget_bounds_new_names((&mut writer, &mut reader));
        clipboard_manager_handoff(reader, writer);
    }
}

#[test]
fn x11_backend_round_trips_through_a_real_server() {
    if live::enabled() {
        live::run();
    }
}
