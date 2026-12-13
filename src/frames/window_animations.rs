use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use smithay::{
    backend::renderer::{
        ContextId,
        element::{Id, memory::MemoryRenderBuffer},
        gles::GlesTexture,
        utils::RendererSurfaceStateUserData,
    },
    desktop::{PopupManager, Window},
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Buffer, Logical, Point, Rectangle, Size, Transform},
    wayland::{
        compositor::{BufferAssignment, SurfaceAttributes, TraversalAction, with_states, with_surface_tree_downward},
        seat::WaylandFocus,
    },
};

use crate::{
    compositor::Lucompositor,
    core::window::{decoration_frame, managed_surface, uses_server_side_decorations},
    frames::animation::{Dim, Effect, RESIZE_COMMIT_TIMEOUT, Running, resize_animation_ready},
};

#[derive(Clone)]
pub struct DecorationPiece {
    pub buffer: MemoryRenderBuffer,
    pub pixels: Size<i32, Buffer>,
    pub rect: Rectangle<i32, Logical>,
    pub alpha: f32,
}

#[derive(Clone)]
pub struct SnapshotPiece {
    pub id: Id,
    pub texture: GlesTexture,
    pub scale: i32,
    pub transform: Transform,
    pub src: Rectangle<f64, Logical>,
    pub rect: Rectangle<f64, Logical>,
}

#[derive(Clone)]
pub struct Snapshot {
    pub context: ContextId<GlesTexture>,
    pub pieces: Vec<SnapshotPiece>,
    pub decorations: Vec<DecorationPiece>,
}

pub struct PendingResize {
    from: Rectangle<i32, Logical>,
    dragged: bool,
    ghost: Option<Snapshot>,
    requested: Instant,
}

pub struct Ghost {
    pub snapshot: Snapshot,
    pub running: Running,
    pub frame: Rectangle<i32, Logical>,
}

pub enum DepartingParts {
    Snapshot(Snapshot),
    Live {
        window: Window,
        render_location: Point<i32, Logical>,
        decorations: Vec<DecorationPiece>,
    },
}

pub struct Departing {
    pub running: Running,
    pub frame: Rectangle<i32, Logical>,
    pub parts: DepartingParts,
}

#[derive(Default)]
pub struct WindowAnimations {
    pub live: HashMap<WlSurface, Running>,
    pub pending_resize: HashMap<WlSurface, PendingResize>,
    pub ghosts: HashMap<WlSurface, Ghost>,
    pub departing: Vec<Departing>,
    pub seen: HashSet<WlSurface>,
    pub popups: HashMap<WlSurface, Instant>,
    pub dims: HashMap<WlSurface, Dim>,
    pub startup: Option<Instant>,
    pub startup_curtain: Option<Id>,
    pub closed_early: HashSet<WlSurface>,
}

impl WindowAnimations {
    pub fn pending_resize_from(&self, surface: &WlSurface) -> Option<Rectangle<i32, Logical>> {
        self.pending_resize
            .get(surface)
            .filter(|pending| !pending.dragged)
            .map(|pending| pending.from)
    }

    pub fn dim_level(&self, surface: &WlSurface, now: Instant) -> f32 {
        self.dims.get(surface).map_or(0.0, |dim| dim.level(now))
    }

    pub fn popup_started(&mut self, popup: &WlSurface, now: Instant) -> Instant {
        *self.popups.entry(popup.clone()).or_insert(now)
    }
}

pub fn capture_surface_tree(
    surface: &WlSurface,
    origin: Point<f64, Logical>,
    context: &ContextId<GlesTexture>,
) -> Vec<SnapshotPiece> {
    let mut pieces = Vec::new();
    with_surface_tree_downward(
        surface,
        origin,
        |_, states, location| {
            let view = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|data| data.lock().unwrap().view());
            match view {
                Some(view) => TraversalAction::DoChildren(*location + view.offset.to_f64()),
                None => TraversalAction::SkipChildren,
            }
        },
        |_, states, location| {
            let Some(data) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return;
            };
            let data = data.lock().unwrap();
            let Some(view) = data.view() else {
                return;
            };
            let Some(texture) = data.texture::<GlesTexture>(context.clone()) else {
                return;
            };
            pieces.push(SnapshotPiece {
                id: Id::new(),
                texture: texture.clone(),
                scale: data.buffer_scale(),
                transform: data.buffer_transform(),
                src: view.src,
                rect: Rectangle::new(*location + view.offset.to_f64(), view.dst.to_f64()),
            });
        },
        |_, _, _| true,
    );
    pieces
}

fn app_owes_a_new_size(window: &Window) -> bool {
    window.toplevel().is_some_and(|toplevel| {
        toplevel
            .with_pending_state(|state| state.size)
            .is_some_and(|size| size != window.geometry().size)
    })
}

pub fn button_center(panel_origin: Point<i32, Logical>, button: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        (panel_origin.x + button.loc.x) as f64 + button.size.w as f64 / 2.0,
        (panel_origin.y + button.loc.y) as f64 + button.size.h as f64 / 2.0,
    ))
}

pub fn taskbar_target(output: Rectangle<i32, Logical>) -> Point<f64, Logical> {
    Point::from((
        output.loc.x as f64 + output.size.w as f64 / 2.0,
        (output.loc.y + output.size.h) as f64,
    ))
}

impl Lucompositor {
    fn minimize_target(&self, window: &Window, output: Rectangle<i32, Logical>) -> Point<f64, Logical> {
        managed_surface(window)
            .and_then(|surface| crate::wayland::foreign_toplevel::minimize_rectangle(&surface))
            .and_then(|(panel, rectangle)| {
                self.space.outputs().find_map(|candidate| {
                    let map = smithay::desktop::layer_map_for_output(candidate);
                    let layer = map.layer_for_surface(&panel, smithay::desktop::WindowSurfaceType::TOPLEVEL)?;
                    let panel_origin = self.space.output_geometry(candidate)?.loc + map.layer_geometry(layer)?.loc;
                    Some(button_center(panel_origin, rectangle))
                })
            })
            .unwrap_or_else(|| taskbar_target(output))
    }

    pub(crate) fn visual_frame(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let geometry = self.space.element_geometry(window)?;
        let fullscreen = managed_surface(window).is_some_and(|surface| self.fullscreen_windows.contains_key(&surface));
        Some(if uses_server_side_decorations(window) && !fullscreen {
            decoration_frame(geometry)
        } else {
            geometry
        })
    }

    fn window_snapshot(&self, window: &Window) -> Option<Snapshot> {
        let context = self.renderer_context.clone()?;
        let surface = window.wl_surface()?;
        let location = self.space.element_location(window)?;
        let origin = (location - window.geometry().loc).to_f64();
        let pieces = capture_surface_tree(&surface, origin, &context);
        if pieces.is_empty() {
            return None;
        }
        let decorations = managed_surface(window)
            .and_then(|surface| self.decoration_recipes.get(&surface).cloned())
            .unwrap_or_default();
        Some(Snapshot {
            context,
            pieces,
            decorations,
        })
    }

    fn is_dialog(&self, window: &Window) -> bool {
        self.dialog_kind(window) != crate::core::window::kind::DialogKind::Window
    }

    pub(crate) fn animate_close(&mut self, window: &Window) {
        if managed_surface(window).is_some_and(|surface| self.animations.closed_early.contains(&surface)) {
            return;
        }
        let animation = self.settings.animation();
        let dialog = self.is_dialog(window);
        let enabled = if dialog {
            animation.dialog_effects()
        } else {
            animation.window_close()
        };
        if !enabled {
            return;
        }
        let (Some(frame), Some(snapshot)) = (self.visual_frame(window), self.window_snapshot(window)) else {
            return;
        };
        let effect = if dialog { Effect::CloseDialog } else { Effect::Close };
        self.animations.departing.push(Departing {
            running: Running::new(effect, Instant::now(), animation.speed),
            frame,
            parts: DepartingParts::Snapshot(snapshot),
        });
    }

    pub(crate) fn animate_minimize(&mut self, window: &Window) {
        let animation = self.settings.animation();
        if !animation.window_minimize() {
            return;
        }
        let Some(frame) = self.visual_frame(window) else {
            return;
        };
        let Some(location) = self.space.element_location(window) else {
            return;
        };
        let Some(output) = self.output_geometry_for_window(window) else {
            return;
        };
        let decorations = managed_surface(window)
            .and_then(|surface| self.decoration_recipes.get(&surface).cloned())
            .unwrap_or_default();
        self.animations.departing.push(Departing {
            running: Running::new(
                Effect::Minimize {
                    target: self.minimize_target(window, output),
                },
                Instant::now(),
                animation.speed,
            ),
            frame,
            parts: DepartingParts::Live {
                window: window.clone(),
                render_location: location - window.geometry().loc,
                decorations,
            },
        });
    }

    pub(crate) fn animate_unminimize(&mut self, surface: &WlSurface) {
        let animation = self.settings.animation();
        if !animation.window_open() {
            return;
        }
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        let Some(output) = self.output_geometry_for_window(&window) else {
            return;
        };
        self.animations.departing.retain(|departing| match &departing.parts {
            DepartingParts::Live { window: leaving, .. } => *leaving != window,
            DepartingParts::Snapshot(_) => true,
        });
        self.animations.live.insert(
            surface.clone(),
            Running::new(
                Effect::Unminimize {
                    source: self.minimize_target(&window, output),
                },
                Instant::now(),
                animation.speed,
            ),
        );
    }

    pub(crate) fn begin_resize_animation(&mut self, window: &Window, dragged: bool) {
        if !self.settings.animation().window_resize() {
            return;
        }
        let (Some(surface), Some(from)) = (managed_surface(window), self.visual_frame(window)) else {
            return;
        };
        let ghost = if dragged { None } else { self.window_snapshot(window) };
        self.animations.pending_resize.insert(
            surface,
            PendingResize {
                from,
                dragged,
                ghost,
                requested: Instant::now(),
            },
        );
    }

    pub(crate) fn note_toplevel_buffer_change(&mut self, surface: &WlSurface) {
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        let buffer = with_states(surface, |states| {
            states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .buffer
                .as_ref()
                .map(|buffer| matches!(buffer, BufferAssignment::Removed))
        });
        match buffer {
            Some(true) if !self.animations.closed_early.contains(surface) => {
                self.animate_close(&window);
                self.animations.closed_early.insert(surface.clone());
                self.animations.seen.remove(surface);
                self.animations.live.remove(surface);
            }
            Some(false) => {
                self.animations.closed_early.remove(surface);
            }
            _ => {}
        }
    }

    pub(crate) fn forget_renderer_textures(&mut self) {
        self.animations.ghosts.clear();
        self.animations.departing.clear();
    }

    pub(crate) fn forget_window_animations(&mut self, surface: &WlSurface) {
        self.animations.live.remove(surface);
        self.animations.pending_resize.remove(surface);
        self.animations.ghosts.remove(surface);
        self.animations.seen.remove(surface);
        self.animations.dims.remove(surface);
        self.animations.closed_early.remove(surface);
        self.decoration_recipes.remove(surface);
    }

    pub(crate) fn update_window_animations(&mut self, now: Instant) {
        let animation = self.settings.animation();
        self.animations.startup.get_or_insert(now);
        self.animations.startup_curtain.get_or_insert_with(Id::new);

        let windows: Vec<Window> = self.space.elements().cloned().collect();
        for window in &windows {
            let Some(surface) = managed_surface(window) else {
                continue;
            };
            if window.toplevel().is_some() {
                for (popup, _) in PopupManager::popups_for_surface(&surface) {
                    self.animations.popup_started(popup.wl_surface(), now);
                }
            }
            if self.animations.seen.contains(&surface)
                || self.pending_placement.contains(&surface)
                || window.geometry().size.w <= 0
                || window.geometry().size.h <= 0
            {
                continue;
            }
            self.animations.seen.insert(surface.clone());
            let dialog = self.is_dialog(window);
            let enabled = if dialog {
                animation.dialog_effects()
            } else {
                animation.window_open()
            };
            if enabled && !self.animations.live.contains_key(&surface) {
                let effect = if dialog { Effect::OpenDialog } else { Effect::Open };
                self.animations
                    .live
                    .insert(surface, Running::new(effect, now, animation.speed));
            }
        }

        let pending: Vec<WlSurface> = self.animations.pending_resize.keys().cloned().collect();
        for surface in pending {
            let window = self.window_for_surface(&surface);
            let frame = window.as_ref().and_then(|window| self.visual_frame(window));
            let app_still_resizing = window.as_ref().is_some_and(app_owes_a_new_size);
            let Some(entry) = self.animations.pending_resize.get(&surface) else {
                continue;
            };
            match frame {
                Some(frame) if resize_animation_ready(entry.from, frame, app_still_resizing) => {
                    let Some(entry) = self.animations.pending_resize.remove(&surface) else {
                        continue;
                    };
                    if entry.dragged {
                        let pointer = self.seat.get_pointer().map(|pointer| pointer.current_location());
                        let frame_f = frame.to_f64();
                        let anchor = pointer.map_or((0.5, 0.0), |pointer| {
                            (
                                ((pointer.x - frame_f.loc.x) / frame_f.size.w.max(1.0)).clamp(0.0, 1.0),
                                ((pointer.y - frame_f.loc.y) / frame_f.size.h.max(1.0)).clamp(0.0, 1.0),
                            )
                        });
                        let start_scale = (
                            f64::from(entry.from.size.w) / f64::from(frame.size.w.max(1)),
                            f64::from(entry.from.size.h) / f64::from(frame.size.h.max(1)),
                        );
                        self.animations.live.insert(
                            surface,
                            Running::new(Effect::Shrink { start_scale, anchor }, now, animation.speed),
                        );
                        continue;
                    }
                    self.animations.live.insert(
                        surface.clone(),
                        Running::new(Effect::Resize { from: entry.from }, now, animation.speed),
                    );
                    if let Some(snapshot) = entry.ghost {
                        self.animations.ghosts.insert(
                            surface,
                            Ghost {
                                snapshot,
                                running: Running::new(Effect::ResizeGhost { to: frame }, now, animation.speed),
                                frame: entry.from,
                            },
                        );
                    }
                }
                Some(_) if now.saturating_duration_since(entry.requested) < RESIZE_COMMIT_TIMEOUT => {}
                _ => {
                    self.animations.pending_resize.remove(&surface);
                }
            }
        }

        self.animations.live.retain(|_, running| !running.finished(now));
        self.animations.ghosts.retain(|_, ghost| !ghost.running.finished(now));
        self.animations.departing.retain(|departing| !departing.running.finished(now));
        self.animations.popups.retain(|popup, _| popup.is_alive());
        self.animations.seen.retain(|surface| surface.is_alive());

        let dim_parents = animation.dialog_effects() && self.settings.attach_modal_dialogs();
        let mut dimmed_now = HashSet::new();
        if dim_parents {
            for window in &windows {
                if !self.is_attached_dialog(window) {
                    continue;
                }
                let Some(parent) = self.parent_window(window).and_then(|parent| managed_surface(&parent)) else {
                    continue;
                };
                dimmed_now.insert(parent);
            }
        }
        dimmed_now.extend(self.hangs.hung.keys().cloned());
        let mut surfaces: HashSet<WlSurface> = self.animations.dims.keys().cloned().collect();
        surfaces.extend(dimmed_now.iter().cloned());
        for surface in surfaces {
            let dimmed = dimmed_now.contains(&surface);
            let current = self.animations.dims.get(&surface).copied().unwrap_or(Dim {
                dimmed: false,
                start: now,
                from: 0.0,
            });
            let next = current.toward(dimmed, now, true);
            if !next.dimmed && next.level(now) <= 0.0 {
                self.animations.dims.remove(&surface);
            } else {
                self.animations.dims.insert(surface, next);
            }
        }
    }

    pub(crate) fn animations_running(&self, now: Instant) -> bool {
        let animation = self.settings.animation();
        let animations = &self.animations;
        !animations.live.is_empty()
            || !animations.ghosts.is_empty()
            || !animations.departing.is_empty()
            || !animations.pending_resize.is_empty()
            || animations.dims.values().any(|dim| {
                let level = dim.level(now);
                if dim.dimmed { level < 1.0 } else { level > 0.0 }
            })
            || (animation.startup_effect()
                && animations
                    .startup
                    .is_some_and(|start| now.saturating_duration_since(start) < crate::frames::animation::SESSION_STARTUP))
            || (animation.menu_effects()
                && animations
                    .popups
                    .values()
                    .any(|start| now.saturating_duration_since(*start) < crate::frames::animation::SHOW_MENU))
            || self.decoration_fades.active(now)
    }

    pub(crate) fn window_look(&self, window: &Window, now: Instant) -> crate::frames::animation::Look {
        let Some(surface) = managed_surface(window) else {
            return crate::frames::animation::Look::identity();
        };
        let Some(frame) = self.visual_frame(window) else {
            return crate::frames::animation::Look::identity();
        };
        if let Some(running) = self.animations.live.get(&surface) {
            return running.look(frame, now);
        }
        if let Some(from) = self.animations.pending_resize_from(&surface) {
            return Effect::Resize { from }.look(frame, 0.0);
        }
        crate::frames::animation::Look::identity()
    }
}
