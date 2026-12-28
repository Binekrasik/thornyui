//! Window surfaces: creating each kind, answering configures, and carrying out window actions.
use super::{
    State,
    surface::{Applied, Frames, Role, Scale, Shape, Window},
};
use crate::{
    Size,
    app::App,
    event::Cursor,
    settings::{
        Icon, KeyboardInteractivity, Layer, LayerSettings, LockSettings, PopupConstraints,
        PopupEdge, PopupPlacement, PopupSettings, ToplevelSettings, WindowId, WindowKind,
        WindowSettings,
    },
    window::{ResizeEdge, WindowAction, WindowState},
};
use smithay_client_toolkit::{
    activation::RequestData,
    session_lock::SessionLock,
    shell::{
        WaylandSurface, wlr_layer,
        xdg::{
            XdgPositioner, XdgShell, XdgSurface,
            popup::Popup,
            window::{DecorationMode, Window as XdgWindow, WindowConfigure, WindowDecorations},
        },
    },
};
use thornyui::{Bounds, geometry::coordinate, shape::corner_reach};
use wayland_client::{
    Proxy,
    protocol::{wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::xdg::shell::client::{xdg_positioner, xdg_toplevel};

/// The session lock while the application holds one or waits for it.
pub(super) struct Lock {
    pub(super) session: SessionLock,
    /// Whether every lock window closed, so the lock is released as soon as the compositor
    /// answers.
    pub(super) releasing: bool,
}

impl<A: App> State<A> {
    /// Creates the surface for the host's new window `id`. Returns whether it exists; the host
    /// forgets windows whose surface could not be created.
    pub(super) fn open(
        &mut self,
        id: WindowId,
        settings: WindowSettings,
        title: &str,
        compositor_decorated: bool,
    ) -> bool {
        let surface = self.globals.compositor.create_surface(&self.qh);
        let surface_id = surface.id();
        let (role, shape, requested, transparent, blur) = match settings {
            WindowSettings::Toplevel(settings) => {
                let role = self.open_toplevel(surface, &settings, title, compositor_decorated);
                (
                    role,
                    Shape::Toplevel {
                        min_size: settings.min_size,
                        max_size: settings.max_size,
                    },
                    settings.size,
                    settings.transparent,
                    settings.blur,
                )
            }
            WindowSettings::Popup(settings) => {
                let Some(role) = self.open_popup(surface, &settings) else {
                    return false;
                };
                (
                    role,
                    Shape::Popup {
                        placement: settings.placement,
                    },
                    settings.placement.size,
                    settings.transparent,
                    false,
                )
            }
            WindowSettings::Layer(settings) => {
                let Some(role) = self.open_layer(surface, &settings) else {
                    return false;
                };
                let (size, transparent, blur) =
                    (settings.size, settings.transparent, settings.blur);
                (role, Shape::Layer(settings), size, transparent, blur)
            }
            WindowSettings::Lock(settings) => {
                let Some(role) = self.open_lock(surface, &settings) else {
                    return false;
                };
                (role, Shape::Lock, Size::ZERO, false, false)
            }
        };
        let input_region = match &shape {
            Shape::Layer(settings) => settings.input_region.clone(),
            _ => None,
        };
        let wl_surface = role.wl_surface().clone();
        let fractional = self
            .globals
            .fractional
            .as_ref()
            .map(|manager| manager.get_fractional_scale(&wl_surface, &self.qh, id));
        let viewport = self
            .globals
            .viewporter
            .as_ref()
            .map(|viewporter| viewporter.get_viewport(&wl_surface, &self.qh, ()));
        let window = Window {
            target: None,
            software: None,
            viewport,
            fractional,
            background_effect: None,
            icon_buffers: None,
            role,
            shape,
            frames: Frames::default(),
            requested,
            suggested: (None, None),
            tiled: false,
            resizing: false,
            size: None,
            scale: Scale::Integer(1),
            applied: Applied::default(),
            transparent,
            opaque_region: None,
            blur,
            input_region,
            compositor_decorated,
            icon: None,
            frame_pending: false,
            respond: false,
            frame_requested_at: None,
            last_present: None,
            input_dirty: false,
            dirty: true,
            logged_named: Vec::new(),
            position: None,
        };
        self.surfaces.insert(surface_id, id);
        self.windows.insert(id, window);
        self.apply_regions(id);
        true
    }

    fn open_toplevel(
        &self,
        surface: WlSurface,
        settings: &ToplevelSettings,
        title: &str,
        compositor_decorated: bool,
    ) -> Role {
        let decorations = if compositor_decorated {
            WindowDecorations::RequestServer
        } else {
            WindowDecorations::RequestClient
        };
        let window = self
            .globals
            .xdg
            .create_window(surface, decorations, &self.qh);
        window.set_title(title);
        if let Some(app_id) = &settings.app_id {
            window.set_app_id(app_id.clone());
        }
        set_size_limits(
            &window,
            settings.resizable,
            settings.size,
            settings.min_size,
            settings.max_size,
        );
        if let Some(parent) = settings.parent.and_then(|parent| self.windows.get(&parent))
            && let Role::Toplevel(parent) = &parent.role
        {
            window.set_parent(Some(parent));
        }
        window.commit();
        Role::Toplevel(window)
    }

    fn open_popup(&self, surface: WlSurface, settings: &PopupSettings) -> Option<Role> {
        let Some(parent) = self.windows.get(&settings.parent) else {
            log::warn!(
                "cannot open a popup on window {}, which has no surface",
                settings.parent
            );
            return None;
        };
        let positioner = positioner(&self.globals.xdg, &settings.placement)?;
        let parent_surface = match &parent.role {
            Role::Toplevel(window) => Some(window.xdg_surface()),
            Role::Popup(popup) => Some(popup.xdg_surface()),
            Role::Layer(_) | Role::Lock(_) => None,
        };
        let popup = match Popup::from_surface(
            parent_surface,
            &positioner,
            &self.qh,
            surface,
            &self.globals.xdg,
        ) {
            Ok(popup) => popup,
            Err(error) => {
                log::warn!("the compositor refused a popup: {error}");
                return None;
            }
        };
        if let Role::Layer(layer) = &parent.role {
            layer.get_popup(popup.xdg_popup());
        }
        if settings.grab {
            match self.grab_serial() {
                Some((seat, serial)) => popup.xdg_popup().grab(seat, serial),
                None => log::warn!("a popup asked for a grab without a recent click or key press"),
            }
        }
        popup.wl_surface().commit();
        Some(Role::Popup(popup))
    }

    fn open_layer(&self, surface: WlSurface, settings: &LayerSettings) -> Option<Role> {
        let Some(shell) = &self.globals.layer_shell else {
            log::warn!("the compositor has no layer shell, so the layer surface cannot open");
            return None;
        };
        let output = settings
            .output
            .as_ref()
            .and_then(|name| self.output_named(name));
        let layer = shell.create_layer_surface(
            &self.qh,
            surface,
            layer_kind(settings.layer),
            Some(settings.namespace.clone()),
            output.as_ref(),
        );
        configure_layer(&layer, settings);
        layer.commit();
        Some(Role::Layer(layer))
    }

    fn open_lock(&mut self, surface: WlSurface, settings: &LockSettings) -> Option<Role> {
        let Some(manager) = &self.globals.session_lock else {
            log::warn!("the compositor cannot lock the session");
            return None;
        };
        let output = match &settings.output {
            Some(name) => self.output_named(name),
            None => self.globals.outputs.outputs().next(),
        };
        let Some(output) = output else {
            log::warn!("no output to put a lock surface on");
            return None;
        };
        if self.lock.is_none() {
            match manager.lock(&self.qh) {
                Ok(session) => {
                    log::debug!("locking the session");
                    self.lock = Some(Lock {
                        session,
                        releasing: false,
                    });
                }
                Err(error) => {
                    log::warn!("could not lock the session: {error}");
                    return None;
                }
            }
        }
        let lock = self.lock.as_mut()?;
        lock.releasing = false;
        let surface = lock.session.create_lock_surface(surface, &output, &self.qh);
        Some(Role::Lock(surface))
    }

    /// The output whose connector is named `name`.
    fn output_named(&self, name: &str) -> Option<wayland_client::protocol::wl_output::WlOutput> {
        self.globals.outputs.outputs().find(|output| {
            self.globals
                .outputs
                .info(output)
                .and_then(|info| info.name)
                .as_deref()
                == Some(name)
        })
    }

    /// Destroys the surface of `id`, which the host closed, and forgets it in every seat.
    pub(super) fn close_surface(&mut self, id: WindowId) {
        let Some(window) = self.windows.remove(&id) else {
            return;
        };
        self.surfaces.remove(&window.wl_surface().id());
        self.drop_pending_motion(id);
        if let (Some(icons), Role::Toplevel(toplevel)) = (&self.globals.icons, &window.role)
            && window.icon.is_some()
        {
            icons.proxy.set_icon(toplevel.xdg_toplevel(), None);
        }
        let was_lock = matches!(window.role, Role::Lock(_));
        drop(window);
        for seat in &mut self.seats {
            seat.forget(id);
        }
        if was_lock
            && !self
                .windows
                .values()
                .any(|w| matches!(w.role, Role::Lock(_)))
        {
            self.release_lock();
        }
    }

    /// Unlocks the session once the last lock surface closed, or as soon as the compositor
    /// confirms the lock if it has not yet.
    fn release_lock(&mut self) {
        let Some(lock) = &mut self.lock else {
            return;
        };
        if lock.session.is_locked() {
            log::debug!("unlocking the session");
            lock.session.unlock();
            self.lock = None;
        } else {
            lock.releasing = true;
        }
    }

    /// The compositor locked the session.
    pub(super) fn locked(&mut self) {
        if self.lock.as_ref().is_some_and(|lock| lock.releasing) {
            self.release_lock();
        } else {
            log::debug!("the session is locked");
        }
    }

    /// The compositor refused the lock or ended it: every lock window closes.
    pub(super) fn lock_finished(&mut self) {
        log::debug!("the session lock finished");
        self.lock = None;
        let locks: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, window)| matches!(window.role, Role::Lock(_)))
            .map(|(&id, _)| id)
            .collect();
        for id in locks {
            self.host.closed(id);
        }
        self.apply_requests();
    }

    pub(super) fn set_title(&mut self, id: WindowId, title: &str) {
        if let Some(Role::Toplevel(toplevel)) = self.windows.get(&id).map(|window| &window.role) {
            toplevel.set_title(title);
        }
    }

    /// Sends the icon of the toplevel `id`, or removes it.
    pub(super) fn set_icon(&mut self, id: WindowId, icon: Option<Icon>) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.icon = icon;
        let (Some(icons), Role::Toplevel(toplevel)) = (&self.globals.icons, &window.role) else {
            return;
        };
        if let Some(value) = &window.icon {
            let (proxy, buffers) = super::icon::create(
                value,
                &icons.sizes,
                &icons.proxy,
                &self.globals.shm,
                &self.qh,
            );
            icons.proxy.set_icon(toplevel.xdg_toplevel(), Some(&proxy));
            proxy.destroy();
            log::debug!(
                "window {id} icon {:?} at {:?}",
                value.name(),
                super::icon::sizes(value, &icons.sizes)
            );
            window.icon_buffers = Some(buffers);
        } else {
            icons.proxy.set_icon(toplevel.xdg_toplevel(), None);
            log::debug!("window {id} icon removed");
            window.icon_buffers = None;
        }
        toplevel.wl_surface().commit();
    }

    /// Sends every toplevel's icon again, after the compositor changed its preferred sizes.
    pub(super) fn resend_icons(&mut self) {
        let icons: Vec<(WindowId, Option<Icon>)> = self
            .windows
            .iter()
            .filter(|(_, window)| window.icon.is_some())
            .map(|(&id, window)| (id, window.icon.clone()))
            .collect();
        for (id, icon) in icons {
            self.set_icon(id, icon);
        }
    }

    pub(super) fn set_decoration_mode(&mut self, id: WindowId, compositor: bool) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.compositor_decorated = compositor;
        if let Role::Toplevel(toplevel) = &window.role {
            toplevel.request_decoration_mode(Some(if compositor {
                DecorationMode::Server
            } else {
                DecorationMode::Client
            }));
        }
    }

    /// Tells the compositor which part of `id` is opaque, which lets it skip drawing what is
    /// behind: none of a transparent window, all of an opaque one but its rounded corners. The
    /// region applies with the next commit.
    pub(super) fn sync_opaque_region(&mut self, id: WindowId) {
        let radius = self.host.corner_radius(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let key = (radius, window.size);
        if window.opaque_region == Some(key) {
            return;
        }
        window.opaque_region = Some(key);
        let surface = window.role.wl_surface();
        if window.transparent {
            surface.set_opaque_region(None);
            return;
        }
        let Ok(region) = smithay_client_toolkit::compositor::Region::new(&self.globals.compositor)
        else {
            return;
        };
        match window.size {
            Some((width, height)) if radius > 0.0 => {
                let reach = corner_reach(radius, coordinate(width.min(height)));
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_possible_wrap,
                    reason = "window sizes and corner radii are small"
                )]
                let (width, height, corner) = (width as i32, height as i32, reach.ceil() as i32);
                region.add(0, corner, width, (height - 2 * corner).max(0));
                region.add(corner, 0, (width - 2 * corner).max(0), height);
            }
            _ => region.add(0, 0, 1_000_000, 1_000_000),
        }
        surface.set_opaque_region(Some(region.wl_region()));
    }

    /// The seat and serial of the last press, which grabs, moves and resizes need.
    pub(super) fn grab_serial(&self) -> Option<(&WlSeat, u32)> {
        let seat = self.seats.get(self.active_seat?)?;
        Some((&seat.handle, seat.serial?))
    }

    /// Sets `id`'s input region and background blur for its current size.
    pub(super) fn apply_regions(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        let surface = window.role.wl_surface().clone();
        let compositor = &self.globals.compositor;
        let region = |rects: &[Bounds]| {
            let region = smithay_client_toolkit::compositor::Region::new(compositor).ok()?;
            for rect in rects {
                region.add(
                    round(rect.x),
                    round(rect.y),
                    round(rect.width),
                    round(rect.height),
                );
            }
            Some(region)
        };
        match &window.input_region {
            None => surface.set_input_region(None),
            Some(rects) => {
                if let Some(region) = region(rects) {
                    surface.set_input_region(Some(region.wl_region()));
                }
            }
        }
        let everything = [Bounds::new(0.0, 0.0, 1.0e6, 1.0e6)];
        if window.blur && window.transparent {
            if window.background_effect.is_none()
                && let Some(manager) = &self.globals.background_effect
            {
                window.background_effect =
                    Some(manager.get_background_effect(&surface, &self.qh, ()));
            }
            if let (Some(effect), Some(region)) = (&window.background_effect, region(&everything)) {
                effect.set_blur_region(Some(region.wl_region()));
            }
        } else if let Some(effect) = window.background_effect.take() {
            effect.destroy();
        }
        surface.commit();
    }

    /// Asks the compositor to focus `id` with an activation token for the last input.
    fn activate(&mut self, id: WindowId) {
        let (Some(activation), Some(window)) = (&self.globals.activation, self.windows.get(&id))
        else {
            log::warn!("the compositor cannot activate windows");
            return;
        };
        let surface = window.wl_surface().clone();
        let seat_and_serial = self
            .grab_serial()
            .map(|(seat, serial)| (seat.clone(), serial));
        activation.request_token(
            &self.qh,
            RequestData {
                app_id: None,
                seat_and_serial,
                surface: Some(surface),
            },
        );
    }

    /// The compositor issued an activation token for the request about `surface`.
    pub(super) fn activation_token(&mut self, token: String, surface: Option<&WlSurface>) {
        if let (Some(activation), Some(surface)) = (&self.globals.activation, surface) {
            activation.activate::<Self>(surface, token);
        }
    }

    // Window actions.

    pub(super) fn perform(&mut self, id: WindowId, action: WindowAction) {
        match action {
            WindowAction::Activate => return self.activate(id),
            WindowAction::SetInputRegion(region) => {
                if let Some(window) = self.windows.get_mut(&id) {
                    window.input_region = region;
                }
                return self.apply_regions(id);
            }
            WindowAction::SetBlur(blur) => {
                if let Some(window) = self.windows.get_mut(&id) {
                    window.blur = blur;
                }
                return self.apply_regions(id);
            }
            _ => {}
        }
        let Some(state) = self.host.window_state(id).cloned() else {
            return;
        };
        let grab = self
            .grab_serial()
            .map(|(seat, serial)| (seat.clone(), serial));
        let Some(window) = self.windows.get_mut(&id) else {
            log::warn!("{action:?} for window {id}, which has no surface");
            return;
        };
        let applied = match &window.role {
            Role::Toplevel(toplevel) => toplevel_action(
                toplevel,
                &state,
                &mut window.shape,
                &mut window.requested,
                window.size,
                &action,
                grab.as_ref().map(|(seat, serial)| (seat, *serial)),
            ),
            Role::Popup(popup) => popup_action(
                popup,
                &mut window.shape,
                &action,
                &self.globals.xdg,
                id.get(),
            ),
            Role::Layer(layer) => {
                layer_action(layer, &mut window.shape, &mut window.requested, &action)
            }
            Role::Lock(_) => false,
        };
        if !applied {
            log::warn!(
                "window {id} is a {:?}, which cannot carry out {action:?}",
                window.role.kind()
            );
            return;
        }
        match action {
            WindowAction::SetResizable(resizable) => {
                // The title bar shows the maximize button and resize borders only when the window
                // can be resized, and a window that can no longer be resized keeps its size.
                let fixed = !resizable
                    && !state.maximized
                    && !state.fullscreen
                    && !window.tiled
                    && window.size.is_some();
                let size = logical_size(window.requested);
                if fixed {
                    window.suggested = (None, None);
                }
                self.host
                    .update_state(id, |state| state.resizable = resizable);
                self.apply_requests();
                if fixed {
                    self.resize(id, size);
                }
            }
            WindowAction::SetSize(_) if window.role.kind() == WindowKind::Toplevel => {
                // Where the compositor leaves the size to the window, the new one applies now.
                let (width, height) = logical_size(window.requested);
                let size = (
                    window.suggested.0.map_or(width, std::num::NonZeroU32::get),
                    window.suggested.1.map_or(height, std::num::NonZeroU32::get),
                );
                if window.size.is_some() {
                    self.resize(id, size);
                }
            }
            _ => {}
        }
    }

    // Configuration from the compositor.

    pub(super) fn configure_toplevel(&mut self, id: WindowId, configure: &WindowConfigure) {
        let Some(resizable) = self.host.window_state(id).map(|state| state.resizable) else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        window.resizing = configure.is_resizing();
        window.tiled = configure.is_tiled_left()
            || configure.is_tiled_right()
            || configure.is_tiled_top()
            || configure.is_tiled_bottom();
        let fixed =
            !resizable && !configure.is_maximized() && !configure.is_fullscreen() && !window.tiled;
        // A window that cannot be resized keeps its size where the compositor allows it.
        window.suggested = if fixed {
            (None, None)
        } else {
            configure.new_size
        };
        let (width, height) = logical_size(window.requested);
        let size = (
            window.suggested.0.map_or(width, std::num::NonZeroU32::get),
            window.suggested.1.map_or(height, std::num::NonZeroU32::get),
        );
        let compositor_decorated = window.compositor_decorated;
        let tiled = window.tiled;
        let server = configure.decoration_mode == DecorationMode::Server;
        self.host.update_state(id, |state| {
            state.maximized = configure.is_maximized();
            state.fullscreen = configure.is_fullscreen();
            state.tiled = tiled;
            if !compositor_decorated {
                // The window asked to draw its own decorations; the compositor still decorates
                // it if it refused. Asking for compositor decorations keeps the last answer, so
                // the choice does not flip back and forth.
                state.compositor_decorations = server;
            }
        });
        self.apply_requests();
        self.resize(id, size);
    }

    pub(super) fn configure_popup(
        &mut self,
        id: WindowId,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::debug!("window {id} popup at {x} {y} {width} {height}");
        let moved = window.position != Some((x, y));
        window.position = Some((x, y));
        let size = (
            u32::try_from(width).unwrap_or(1).max(1),
            u32::try_from(height).unwrap_or(1).max(1),
        );
        if moved {
            #[expect(
                clippy::cast_precision_loss,
                reason = "popup positions are small logical coordinates"
            )]
            self.host.moved(id, x as f32, y as f32);
            self.apply_requests();
        }
        self.resize(id, size);
    }

    pub(super) fn configure_layer(&mut self, id: WindowId, width: u32, height: u32) {
        let Some(window) = self.windows.get_mut(&id) else {
            return;
        };
        log::debug!("window {id} layer configured {width} {height}");
        let (requested_width, requested_height) = logical_size(window.requested);
        let size = (
            if width == 0 { requested_width } else { width },
            if height == 0 {
                requested_height
            } else {
                height
            },
        );
        self.resize(id, size);
    }

    pub(super) fn configure_lock(&mut self, id: WindowId, width: u32, height: u32) {
        log::debug!("window {id} lock surface configured {width} {height}");
        self.resize(id, (width, height));
    }
}

/// Sends a layer surface's settings to the compositor; a commit applies them.
fn configure_layer(layer: &wlr_layer::LayerSurface, settings: &LayerSettings) {
    let (width, height) = (whole(settings.size.width), whole(settings.size.height));
    layer.set_layer(layer_kind(settings.layer));
    layer.set_anchor(wlr_layer::Anchor::from_bits_truncate(u32::from(
        settings.anchor.bits(),
    )));
    layer.set_size(width, height);
    layer.set_exclusive_zone(settings.exclusive_zone);
    let margin = settings.margin;
    layer.set_margin(margin.top, margin.right, margin.bottom, margin.left);
    layer.set_keyboard_interactivity(match settings.keyboard {
        KeyboardInteractivity::None => wlr_layer::KeyboardInteractivity::None,
        KeyboardInteractivity::Exclusive => wlr_layer::KeyboardInteractivity::Exclusive,
        KeyboardInteractivity::OnDemand => wlr_layer::KeyboardInteractivity::OnDemand,
    });
}

/// Carries out `action` on a toplevel in `state`. Returns whether a toplevel can.
fn toplevel_action(
    toplevel: &XdgWindow,
    state: &WindowState,
    shape: &mut Shape,
    requested: &mut Size,
    size: Option<(u32, u32)>,
    action: &WindowAction,
    grab: Option<(&WlSeat, u32)>,
) -> bool {
    let Shape::Toplevel { min_size, max_size } = shape else {
        return false;
    };
    let mut resizable = state.resizable;
    match *action {
        WindowAction::Drag => {
            if let Some((seat, serial)) = grab {
                toplevel.move_(seat, serial);
            }
        }
        WindowAction::Resize(edge) => {
            if let Some((seat, serial)) = grab
                && state.resizable
            {
                toplevel.resize(seat, serial, resize_edge(edge));
            }
        }
        WindowAction::Minimize => toplevel.set_minimized(),
        WindowAction::Maximize => toplevel.set_maximized(),
        WindowAction::Restore => toplevel.unset_maximized(),
        WindowAction::ToggleMaximize => {
            if state.maximized {
                toplevel.unset_maximized();
            } else {
                toplevel.set_maximized();
            }
        }
        WindowAction::Fullscreen(true) => toplevel.set_fullscreen(None),
        WindowAction::Fullscreen(false) => toplevel.unset_fullscreen(),
        WindowAction::ShowMenu { x, y } => {
            if let Some((seat, serial)) = grab {
                toplevel.show_window_menu(seat, serial, (round(x), round(y)));
            }
        }
        WindowAction::SetMinSize(size) => *min_size = size,
        WindowAction::SetMaxSize(size) => *max_size = size,
        WindowAction::SetSize(size) => *requested = size,
        WindowAction::SetResizable(value) => {
            if state.resizable && !value && !state.maximized && !state.fullscreen {
                // The window keeps the size it has now.
                if let Some((width, height)) = size {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "window sizes are small logical sizes"
                    )]
                    let current = Size::new(width as f32, height as f32);
                    *requested = current;
                }
            }
            resizable = value;
        }
        _ => return false,
    }
    if matches!(
        action,
        WindowAction::SetMinSize(_)
            | WindowAction::SetMaxSize(_)
            | WindowAction::SetSize(_)
            | WindowAction::SetResizable(_)
    ) {
        set_size_limits(toplevel, resizable, *requested, *min_size, *max_size);
        toplevel.commit();
    }
    true
}

/// Tells the compositor how far it may resize a toplevel: within `min_size` and `max_size`, or
/// not at all when it is not `resizable`, which pins both limits to `size`.
fn set_size_limits(
    toplevel: &XdgWindow,
    resizable: bool,
    size: Size,
    min_size: Option<Size>,
    max_size: Option<Size>,
) {
    let (min, max) = if resizable {
        (min_size.map(logical_size), max_size.map(logical_size))
    } else {
        let fixed = Some(logical_size(size));
        (fixed, fixed)
    };
    toplevel.set_min_size(min);
    toplevel.set_max_size(max);
}

/// Carries out `action` on a popup. Returns whether a popup can.
fn popup_action(
    popup: &Popup,
    shape: &mut Shape,
    action: &WindowAction,
    xdg: &XdgShell,
    token: u64,
) -> bool {
    let Shape::Popup { placement } = shape else {
        return false;
    };
    match action {
        WindowAction::SetSize(size) => placement.size = *size,
        WindowAction::Reposition(new) => *placement = *new,
        _ => return false,
    }
    reposition(popup, xdg, placement, token);
    true
}

/// Carries out `action` on a layer surface. Returns whether a layer surface can.
fn layer_action(
    layer: &wlr_layer::LayerSurface,
    shape: &mut Shape,
    requested: &mut Size,
    action: &WindowAction,
) -> bool {
    let Shape::Layer(settings) = shape else {
        return false;
    };
    match *action {
        WindowAction::SetSize(size) => {
            settings.size = size;
            *requested = size;
        }
        WindowAction::SetLayer(value) => settings.layer = value,
        WindowAction::SetAnchor(value) => settings.anchor = value,
        WindowAction::SetExclusiveZone(value) => settings.exclusive_zone = value,
        WindowAction::SetMargin(value) => settings.margin = value,
        WindowAction::SetKeyboardInteractivity(value) => settings.keyboard = value,
        _ => return false,
    }
    configure_layer(layer, settings);
    layer.commit();
    true
}

/// Moves `popup` to `placement`, with the same constraints a new popup would get.
fn reposition(popup: &Popup, xdg: &XdgShell, placement: &PopupPlacement, token: u64) {
    if popup.xdg_popup().version() < 3 {
        log::warn!("the compositor cannot move popups");
        return;
    }
    let Some(positioner) = positioner(xdg, placement) else {
        return;
    };
    popup.reposition(
        &positioner,
        u32::try_from(token % u64::from(u32::MAX)).unwrap_or(0),
    );
}

/// An `xdg_positioner` for `placement`: its size, anchor, gravity, offset, the adjustments the
/// compositor may make when it does not fit, and whether it follows its parent.
fn positioner(xdg: &XdgShell, placement: &PopupPlacement) -> Option<XdgPositioner> {
    let positioner = match XdgPositioner::new(xdg) {
        Ok(positioner) => positioner,
        Err(error) => {
            log::warn!("could not place a popup: {error}");
            return None;
        }
    };
    let (width, height) = logical_size(placement.size);
    positioner.set_size(to_i32(width).max(1), to_i32(height).max(1));
    let rect = placement.anchor_rect;
    positioner.set_anchor_rect(
        round(rect.x),
        round(rect.y),
        round(rect.width).max(1),
        round(rect.height).max(1),
    );
    positioner.set_anchor(anchor(placement.anchor));
    positioner.set_gravity(gravity(placement.gravity));
    positioner.set_offset(round(placement.offset.0), round(placement.offset.1));
    positioner.set_constraint_adjustment(constraint_adjustment(placement.constraints));
    if placement.reactive && positioner.version() >= 3 {
        positioner.set_reactive();
    }
    Some(positioner)
}

fn constraint_adjustment(constraints: PopupConstraints) -> xdg_positioner::ConstraintAdjustment {
    use xdg_positioner::ConstraintAdjustment as Adjust;
    [
        (constraints.slide_x, Adjust::SlideX),
        (constraints.slide_y, Adjust::SlideY),
        (constraints.flip_x, Adjust::FlipX),
        (constraints.flip_y, Adjust::FlipY),
        (constraints.resize_x, Adjust::ResizeX),
        (constraints.resize_y, Adjust::ResizeY),
    ]
    .into_iter()
    .filter(|&(on, _)| on)
    .fold(Adjust::empty(), |all, (_, flag)| all | flag)
}

/// Sends the window's scale, and `source`, the physical size of the part of a larger buffer to
/// show, to the compositor before the frame that uses them, and returns whether they changed.
pub(super) fn apply_scale(window: &mut Window, source: Option<(u32, u32)>) -> bool {
    let surface = window.role.wl_surface();
    let wanted = match window.scale {
        Scale::Integer(scale) => Applied {
            buffer_scale: scale.max(1),
            destination: None,
            source,
        },
        Scale::Fractional(_) => Applied {
            buffer_scale: 1,
            destination: window.size,
            source,
        },
    };
    let current = window.applied;
    if wanted.buffer_scale != current.buffer_scale && surface.version() >= 3 {
        surface.set_buffer_scale(wanted.buffer_scale);
    }
    if wanted.destination != current.destination
        && let Some(viewport) = &window.viewport
    {
        match wanted.destination {
            Some((width, height)) => viewport.set_destination(to_i32(width), to_i32(height)),
            None => viewport.set_destination(-1, -1),
        }
    }
    if wanted.source != current.source
        && let Some(viewport) = &window.viewport
    {
        match wanted.source {
            Some((width, height)) => {
                let scale = f64::from(wanted.buffer_scale);
                viewport.set_source(
                    0.0,
                    0.0,
                    f64::from(width) / scale,
                    f64::from(height) / scale,
                );
            }
            None => viewport.set_source(-1.0, -1.0, -1.0, -1.0),
        }
    }
    window.applied = wanted;
    wanted != current
}

const fn layer_kind(layer: Layer) -> wlr_layer::Layer {
    match layer {
        Layer::Background => wlr_layer::Layer::Background,
        Layer::Bottom => wlr_layer::Layer::Bottom,
        Layer::Top => wlr_layer::Layer::Top,
        Layer::Overlay => wlr_layer::Layer::Overlay,
    }
}

const fn anchor(edge: PopupEdge) -> xdg_positioner::Anchor {
    use xdg_positioner::Anchor;
    match edge {
        PopupEdge::Center => Anchor::None,
        PopupEdge::Top => Anchor::Top,
        PopupEdge::Bottom => Anchor::Bottom,
        PopupEdge::Left => Anchor::Left,
        PopupEdge::Right => Anchor::Right,
        PopupEdge::TopLeft => Anchor::TopLeft,
        PopupEdge::TopRight => Anchor::TopRight,
        PopupEdge::BottomLeft => Anchor::BottomLeft,
        PopupEdge::BottomRight => Anchor::BottomRight,
    }
}

const fn gravity(edge: PopupEdge) -> xdg_positioner::Gravity {
    use xdg_positioner::Gravity;
    match edge {
        PopupEdge::Center => Gravity::None,
        PopupEdge::Top => Gravity::Top,
        PopupEdge::Bottom => Gravity::Bottom,
        PopupEdge::Left => Gravity::Left,
        PopupEdge::Right => Gravity::Right,
        PopupEdge::TopLeft => Gravity::TopLeft,
        PopupEdge::TopRight => Gravity::TopRight,
        PopupEdge::BottomLeft => Gravity::BottomLeft,
        PopupEdge::BottomRight => Gravity::BottomRight,
    }
}

const fn resize_edge(edge: ResizeEdge) -> xdg_toplevel::ResizeEdge {
    match edge {
        ResizeEdge::Top => xdg_toplevel::ResizeEdge::Top,
        ResizeEdge::Bottom => xdg_toplevel::ResizeEdge::Bottom,
        ResizeEdge::Left => xdg_toplevel::ResizeEdge::Left,
        ResizeEdge::Right => xdg_toplevel::ResizeEdge::Right,
        ResizeEdge::TopLeft => xdg_toplevel::ResizeEdge::TopLeft,
        ResizeEdge::TopRight => xdg_toplevel::ResizeEdge::TopRight,
        ResizeEdge::BottomLeft => xdg_toplevel::ResizeEdge::BottomLeft,
        ResizeEdge::BottomRight => xdg_toplevel::ResizeEdge::BottomRight,
    }
}

pub(super) const fn cursor_icon(
    cursor: Cursor,
) -> smithay_client_toolkit::seat::pointer::CursorIcon {
    use smithay_client_toolkit::seat::pointer::CursorIcon;
    match cursor {
        Cursor::Text => CursorIcon::Text,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Resize(edge) => match edge {
            ResizeEdge::Top => CursorIcon::NResize,
            ResizeEdge::Bottom => CursorIcon::SResize,
            ResizeEdge::Left => CursorIcon::WResize,
            ResizeEdge::Right => CursorIcon::EResize,
            ResizeEdge::TopLeft => CursorIcon::NwResize,
            ResizeEdge::TopRight => CursorIcon::NeResize,
            ResizeEdge::BottomLeft => CursorIcon::SwResize,
            ResizeEdge::BottomRight => CursorIcon::SeResize,
        },
        Cursor::Move => CursorIcon::Move,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::ColumnResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::Progress => CursorIcon::Progress,
        _ => CursorIcon::Default,
    }
}

/// A logical extent rounded to a whole, non-negative number of pixels.
pub(super) fn whole(extent: f32) -> u32 {
    if extent.is_finite() && extent > 0.0 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the extent is positive and finite"
        )]
        let value = extent.round().min(f32::from(u16::MAX)) as u32;
        value
    } else {
        0
    }
}

/// A logical size as whole pixels, at least one by one.
pub(super) fn logical_size(size: Size) -> (u32, u32) {
    (whole(size.width).max(1), whole(size.height).max(1))
}

pub(super) fn round(value: f32) -> i32 {
    if value.is_finite() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "logical coordinates are far inside the i32 range"
        )]
        let value = value.round().clamp(-1e6, 1e6) as i32;
        value
    } else {
        0
    }
}

fn to_i32(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}
