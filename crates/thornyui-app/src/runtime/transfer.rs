//! Data transfers with other clients: the clipboard, the primary selection and drops.
//!
//! Every transfer is a pipe the event loop reads or writes without blocking, a little at a time
//! as it becomes ready. A transfer that takes longer than [`TIMEOUT`] is abandoned, received
//! data stops at [`MAX_RECEIVE`] bytes, and at most [`MAX_SENDS`] offers are written at once, so
//! a stuck or hostile client can neither hang the application nor make it use unbounded memory
//! or threads.
use super::State;
use crate::{
    ClipboardRequest, WidgetId,
    app::{App, AppEvent, Dropped},
    event::Input,
    settings::WindowId,
};
use smithay_client_toolkit::{
    data_device_manager::{ReadPipe, WritePipe, data_offer::DragOffer},
    reexports::calloop::{
        LoopHandle, PostAction, RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
};
use std::{
    collections::HashMap,
    io::{ErrorKind, Read, Write},
    os::{fd::AsFd, unix::ffi::OsStringExt},
    path::PathBuf,
    rc::Rc,
    time::Duration,
};
use wayland_client::protocol::wl_data_device_manager::DndAction;

/// The most bytes read from one transfer. Larger offers are cut off and dropped.
pub(super) const MAX_RECEIVE: usize = 64 << 20;

/// How long a transfer may take before it is abandoned.
pub(super) const TIMEOUT: Duration = Duration::from_secs(5);

/// The most offers written to other clients at the same time.
pub(super) const MAX_SENDS: usize = 16;

/// The text formats offered and accepted, preferred first.
pub(super) const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// The format of dropped files.
const URI_LIST: &str = "text/uri-list";

/// How many bytes each readiness reads or writes at most. A pipe accepts this much without
/// blocking once it reports it is writable.
const CHUNK: usize = 4096;

/// The transfers in flight and what the application offers.
#[derive(Default)]
pub(super) struct Transfers {
    next: u64,
    active: HashMap<u64, Active>,
    /// The text the application put on the clipboard.
    pub(super) clipboard: Option<Rc<[u8]>>,
    /// The text the application offers as the primary selection.
    pub(super) primary: Option<Rc<[u8]>>,
    /// The drag offer over one of the application's windows.
    pub(super) drag: Option<(WindowId, DragOffer)>,
}

struct Active {
    pipe: RegistrationToken,
    timer: Option<RegistrationToken>,
    sending: bool,
}

impl Transfers {
    fn sends(&self) -> usize {
        self.active.values().filter(|active| active.sending).count()
    }

    /// Removes transfer `id` from the loop.
    fn finish<A: App>(&mut self, id: u64, handle: &LoopHandle<'static, State<A>>) {
        if let Some(active) = self.active.remove(&id) {
            handle.remove(active.pipe);
            if let Some(timer) = active.timer {
                handle.remove(timer);
            }
        }
    }

    /// Abandons every transfer, at shutdown.
    pub(super) fn cancel_all<A: App>(&mut self, handle: &LoopHandle<'static, State<A>>) {
        let ids: Vec<u64> = self.active.keys().copied().collect();
        for id in ids {
            self.finish(id, handle);
        }
    }
}

/// Makes a pipe's reads and writes return instead of waiting.
fn nonblocking(fd: impl AsFd) {
    let flags = rustix::fs::fcntl_getfl(&fd).unwrap_or(rustix::fs::OFlags::empty());
    if let Err(error) = rustix::fs::fcntl_setfl(&fd, flags | rustix::fs::OFlags::NONBLOCK) {
        log::debug!("could not make a transfer pipe non-blocking: {error}");
    }
}

impl<A: App> State<A> {
    /// Carries out a widget's clipboard request from window `id`.
    pub(super) fn clipboard(&mut self, id: WindowId, request: ClipboardRequest) {
        match request {
            ClipboardRequest::Copy(text) => self.offer_clipboard(text),
            ClipboardRequest::Paste(target) => self.paste(id, target, false),
            ClipboardRequest::SetPrimary(text) => self.offer_primary(text),
            ClipboardRequest::PastePrimary(target) => self.paste(id, target, true),
            other => log::debug!("window {id} clipboard request {other:?} is not supported"),
        }
    }

    fn offer_clipboard(&mut self, text: String) {
        self.transfers.clipboard = Some(Rc::from(text.into_bytes()));
        let Some(index) = self.active_seat else {
            return;
        };
        let (Some(manager), Some(seat)) =
            (&self.globals.data_device_manager, self.seats.get_mut(index))
        else {
            return;
        };
        if let (Some(device), Some(serial)) = (&seat.data_device, seat.serial) {
            let source = manager.create_copy_paste_source(&self.qh, TEXT_MIMES);
            source.set_selection(device, serial);
            seat.copy_source = Some(source);
        }
    }

    fn offer_primary(&mut self, text: String) {
        self.transfers.primary = Some(Rc::from(text.into_bytes()));
        let Some(index) = self.active_seat else {
            return;
        };
        let (Some(manager), Some(seat)) =
            (&self.globals.primary_selection, self.seats.get_mut(index))
        else {
            return;
        };
        if let (Some(device), Some(serial)) = (&seat.primary_device, seat.serial) {
            let source = manager.create_selection_source(&self.qh, TEXT_MIMES);
            source.set_selection(device, serial);
            seat.primary_source = Some(source);
        }
    }

    /// Reads the clipboard, or the primary selection, as text for widget `target` in window
    /// `id`.
    fn paste(&mut self, id: WindowId, target: WidgetId, primary: bool) {
        let seat = self.active_seat.and_then(|index| self.seats.get(index));
        let ours = seat.is_some_and(|seat| {
            if primary {
                seat.primary_source.is_some()
            } else {
                seat.copy_source.is_some()
            }
        });
        let own = if primary {
            self.transfers.primary.clone()
        } else {
            self.transfers.clipboard.clone()
        };
        // While the application owns the selection, paste from memory instead of a pipe to
        // itself.
        if ours || seat.is_none() {
            if let Some(bytes) = own {
                self.deliver_paste(id, target, &bytes);
            }
            return;
        }
        let pipe = seat.and_then(|seat| {
            if primary {
                let offer = seat.primary_device.as_ref()?.data().selection_offer()?;
                let mime = offer.with_mime_types(pick_text)?;
                offer.receive(mime).ok()
            } else {
                let offer = seat.data_device.as_ref()?.data().selection_offer()?;
                let mime = offer.with_mime_types(pick_text)?;
                offer.receive(mime).ok()
            }
        });
        match pipe {
            Some(pipe) => {
                if let Err(error) = self.connection.flush() {
                    log::debug!("could not flush a paste request: {error}");
                }
                self.receive(pipe, move |state, bytes| {
                    if let Some(bytes) = bytes {
                        state.deliver_paste(id, target, &bytes);
                    }
                });
            }
            None => {
                if let Some(bytes) = own {
                    self.deliver_paste(id, target, &bytes);
                }
            }
        }
    }

    fn deliver_paste(&mut self, id: WindowId, target: WidgetId, bytes: &[u8]) {
        match std::str::from_utf8(bytes) {
            Ok(text) => self.input(
                id,
                Input::Paste {
                    target: Some(target),
                    text: text.to_owned(),
                },
            ),
            Err(error) => log::debug!("pasted text is not UTF-8: {error}"),
        }
    }

    /// Writes `bytes` to another client that asked for an offer of ours.
    pub(super) fn send(&mut self, pipe: WritePipe, bytes: Rc<[u8]>) {
        if self.transfers.sends() >= MAX_SENDS {
            log::warn!("too many clipboard transfers at once; refusing another");
            return;
        }
        nonblocking(&pipe);
        let id = self.transfers.next;
        self.transfers.next += 1;
        let mut written = 0;
        let inserted = self
            .loop_handle
            .insert_source(pipe, move |(), file, state| {
                let mut file: &std::fs::File = file;
                while written < bytes.len() {
                    let end = (written + CHUNK).min(bytes.len());
                    match file.write(&bytes[written..end]) {
                        Ok(0) => break,
                        Ok(count) => written += count,
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            return PostAction::Continue;
                        }
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(error) => {
                            log::debug!("a clipboard transfer failed: {error}");
                            break;
                        }
                    }
                }
                state.transfers.finish(id, &state.loop_handle);
                PostAction::Remove
            });
        self.track(id, inserted.map_err(|error| error.error), true);
    }

    /// Reads all of `pipe`, up to [`MAX_RECEIVE`] bytes, then calls `done` with the bytes, or
    /// with `None` when the transfer failed, was too large or took too long.
    pub(super) fn receive(
        &mut self,
        pipe: ReadPipe,
        done: impl FnOnce(&mut Self, Option<Vec<u8>>) + 'static,
    ) {
        nonblocking(&pipe);
        let id = self.transfers.next;
        self.transfers.next += 1;
        let mut bytes = Vec::new();
        let mut done = Some(done);
        let inserted = self
            .loop_handle
            .insert_source(pipe, move |(), file, state| {
                let mut file: &std::fs::File = file;
                let mut chunk = [0_u8; CHUNK];
                let result = loop {
                    match file.read(&mut chunk) {
                        Ok(0) => break Some(std::mem::take(&mut bytes)),
                        Ok(count) => {
                            if bytes.len() + count > MAX_RECEIVE {
                                log::warn!("dropped a transfer larger than {MAX_RECEIVE} bytes");
                                break None;
                            }
                            bytes.extend_from_slice(&chunk[..count]);
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            return PostAction::Continue;
                        }
                        Err(error) if error.kind() == ErrorKind::Interrupted => {}
                        Err(error) => {
                            log::debug!("a transfer failed: {error}");
                            break None;
                        }
                    }
                };
                state.transfers.finish(id, &state.loop_handle);
                if let Some(done) = done.take() {
                    done(state, result);
                }
                PostAction::Remove
            });
        self.track(id, inserted.map_err(|error| error.error), false);
    }

    /// Records transfer `id`, whose pipe is registered as `pipe`, and abandons it after
    /// [`TIMEOUT`].
    fn track(
        &mut self,
        id: u64,
        pipe: Result<RegistrationToken, smithay_client_toolkit::reexports::calloop::Error>,
        sending: bool,
    ) {
        let pipe = match pipe {
            Ok(pipe) => pipe,
            Err(error) => {
                log::debug!("could not watch a transfer pipe: {error}");
                return;
            }
        };
        let timer = self
            .loop_handle
            .insert_source(Timer::from_duration(TIMEOUT), move |_, (), state| {
                if state.transfers.active.contains_key(&id) {
                    log::warn!("abandoned a transfer that took longer than {TIMEOUT:?}");
                    state.transfers.finish(id, &state.loop_handle);
                }
                TimeoutAction::Drop
            })
            .map_err(|error| log::debug!("could not time a transfer: {}", error.error))
            .ok();
        self.transfers.active.insert(
            id,
            Active {
                pipe,
                timer,
                sending,
            },
        );
    }

    // Drag and drop onto the application's windows.

    /// A drag entered window `id`: accept files and text.
    pub(super) fn drag_entered(&mut self, id: WindowId, offer: DragOffer) {
        let mime = offer.with_mime_types(pick_drop);
        offer.accept_mime_type(offer.serial, mime);
        if offer.source_actions.contains(DndAction::Copy) {
            offer.set_actions(DndAction::Copy, DndAction::Copy);
        } else {
            offer.set_actions(DndAction::Move, DndAction::Move);
        }
        self.transfers.drag = Some((id, offer));
    }

    pub(super) fn drag_left(&mut self) {
        self.transfers.drag = None;
    }

    /// The user dropped what was dragged over a window: read it and tell the application.
    pub(super) fn dropped(&mut self, offer: Option<DragOffer>) {
        let Some((id, _)) = self.transfers.drag.take() else {
            return;
        };
        let Some(offer) = offer else {
            return;
        };
        let Some(mime) = offer.with_mime_types(pick_drop) else {
            offer.finish();
            return;
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "drop positions are small logical coordinates"
        )]
        let (x, y) = (offer.x as f32, offer.y as f32);
        let files = mime == URI_LIST;
        match offer.receive(mime) {
            Ok(pipe) => {
                if let Err(error) = self.connection.flush() {
                    log::debug!("could not flush a drop request: {error}");
                }
                self.receive(pipe, move |state, bytes| {
                    offer.finish();
                    let Some(dropped) = bytes.and_then(|bytes| parse_drop(&bytes, files, x, y))
                    else {
                        return;
                    };
                    state.host.event(id, &AppEvent::Dropped(dropped));
                    state.apply_requests();
                });
            }
            Err(error) => {
                log::debug!("could not read a drop: {error}");
                offer.finish();
            }
        }
    }
}

/// The text format to read from an offer of `mimes`.
fn pick_text(mimes: &[String]) -> Option<String> {
    TEXT_MIMES
        .into_iter()
        .find(|wanted| mimes.iter().any(|offered| offered == wanted))
        .map(str::to_owned)
}

/// The format to read from a drop of `mimes`: files first, then text.
fn pick_drop(mimes: &[String]) -> Option<String> {
    if mimes.iter().any(|mime| mime == URI_LIST) {
        return Some(URI_LIST.to_owned());
    }
    pick_text(mimes)
}

/// What a drop of `bytes` holds: local file paths from a `text/uri-list`, or text.
fn parse_drop(bytes: &[u8], files: bool, x: f32, y: f32) -> Option<Dropped> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !files {
        return Some(Dropped::Text {
            text: text.to_owned(),
            x,
            y,
        });
    }
    let paths: Vec<PathBuf> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(file_path)
        .collect();
    (!paths.is_empty()).then_some(Dropped::Files { paths, x, y })
}

/// The local path of a `file://` URI, with percent escapes decoded.
fn file_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // Skip an authority such as "localhost" up to the path's first slash.
    let path = &rest[rest.find('/')?..];
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            let value = u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?;
            decoded.push(value);
        } else {
            decoded.push(byte);
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

#[cfg(test)]
mod tests {
    use super::{Dropped, file_path, parse_drop};
    use std::path::PathBuf;

    #[test]
    fn dropped_uri_lists_become_local_paths() {
        assert_eq!(
            file_path("file:///home/user/My%20File.txt"),
            Some(PathBuf::from("/home/user/My File.txt"))
        );
        assert_eq!(
            file_path("file://localhost/tmp/a"),
            Some(PathBuf::from("/tmp/a"))
        );
        assert_eq!(file_path("https://example.com/a"), None);
        assert_eq!(file_path("file:///bad%zz"), None);
        let list = b"# comment\r\nfile:///a\r\n\r\nfile:///b%2Fc\r\n";
        assert_eq!(
            parse_drop(list, true, 1.0, 2.0),
            Some(Dropped::Files {
                paths: vec![PathBuf::from("/a"), PathBuf::from("/b/c")],
                x: 1.0,
                y: 2.0
            })
        );
        assert_eq!(parse_drop(b"https://x", true, 0.0, 0.0), None);
        assert_eq!(
            parse_drop(b"hello", false, 0.0, 0.0),
            Some(Dropped::Text {
                text: "hello".to_owned(),
                x: 0.0,
                y: 0.0
            })
        );
    }
}
