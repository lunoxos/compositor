use std::time::{Duration, Instant};

use smithay::utils::{Logical, Point, Rectangle};

pub const SHOW_WINDOW: Duration = Duration::from_millis(150);
pub const SHOW_DIALOG: Duration = Duration::from_millis(100);
pub const CLOSE_WINDOW: Duration = Duration::from_millis(150);
pub const CLOSE_DIALOG: Duration = Duration::from_millis(100);
pub const MINIMIZE_WINDOW: Duration = Duration::from_millis(400);
pub const RESIZE_WINDOW: Duration = Duration::from_millis(250);
pub const DIM_WINDOW: Duration = Duration::from_millis(500);
pub const UNDIM_WINDOW: Duration = Duration::from_millis(250);
pub const SHOW_MENU: Duration = Duration::from_millis(100);
pub const SESSION_STARTUP: Duration = Duration::from_millis(1000);
pub const BUTTON_HOVER: Duration = Duration::from_millis(500);
pub const BUTTON_PRESS: Duration = Duration::from_millis(200);
pub const BACKDROP_CHANGE: Duration = Duration::from_millis(200);
pub const RESIZE_COMMIT_TIMEOUT: Duration = Duration::from_millis(1000);

pub fn resize_animation_ready(
    from: Rectangle<i32, Logical>,
    frame: Rectangle<i32, Logical>,
    app_still_resizing: bool,
) -> bool {
    frame.size != from.size || (frame.loc != from.loc && !app_still_resizing)
}
pub const DIM_BRIGHTNESS: f32 = 0.3;
const OPEN_SCALE_X: f64 = 0.01;
const OPEN_SCALE_Y: f64 = 0.05;
const CLOSE_SCALE: f64 = 0.8;

pub fn ease_out_quad(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

pub fn ease_out_expo(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 { 1.0 } else { 1.0 - 2f64.powf(-10.0 * t) }
}

pub fn progress(start: Instant, duration: Duration, now: Instant) -> f64 {
    if duration.is_zero() {
        return 1.0;
    }
    (now.saturating_duration_since(start).as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0)
}

pub fn scaled(duration: Duration, speed: f64) -> Duration {
    duration.mul_f64(speed.max(0.0))
}

fn lerp(from: f64, to: f64, t: f64) -> f64 {
    if t >= 1.0 { to } else { from + (to - from) * t }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub alpha: f32,
    pub scale: (f64, f64),
    pub pivot: Point<f64, Logical>,
    pub offset: Point<f64, Logical>,
}

impl Look {
    pub fn identity() -> Self {
        Self {
            alpha: 1.0,
            scale: (1.0, 1.0),
            pivot: Point::from((0.0, 0.0)),
            offset: Point::from((0.0, 0.0)),
        }
    }

    pub fn is_identity(&self) -> bool {
        self.alpha >= 1.0 && self.scale == (1.0, 1.0) && self.offset == Point::from((0.0, 0.0))
    }

    #[cfg(test)]
    pub fn apply(&self, point: Point<f64, Logical>) -> Point<f64, Logical> {
        Point::from((
            self.pivot.x + (point.x - self.pivot.x) * self.scale.0 + self.offset.x,
            self.pivot.y + (point.y - self.pivot.y) * self.scale.1 + self.offset.y,
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    Open,
    OpenDialog,
    Close,
    CloseDialog,
    Minimize { target: Point<f64, Logical> },
    Unminimize { source: Point<f64, Logical> },
    Resize { from: Rectangle<i32, Logical> },
    ResizeGhost { to: Rectangle<i32, Logical> },
    Shrink { start_scale: (f64, f64), anchor: (f64, f64) },
}

impl Effect {
    pub fn duration(&self, speed: f64) -> Duration {
        let base = match self {
            Effect::Open => SHOW_WINDOW,
            Effect::OpenDialog => SHOW_DIALOG,
            Effect::Close => CLOSE_WINDOW,
            Effect::CloseDialog => CLOSE_DIALOG,
            Effect::Minimize { .. } | Effect::Unminimize { .. } => MINIMIZE_WINDOW,
            Effect::Resize { .. } | Effect::ResizeGhost { .. } | Effect::Shrink { .. } => RESIZE_WINDOW,
        };
        scaled(base, speed)
    }

    pub fn look(&self, frame: Rectangle<i32, Logical>, t: f64) -> Look {
        let frame = frame.to_f64();
        let center = Point::from((frame.loc.x + frame.size.w / 2.0, frame.loc.y + frame.size.h / 2.0));
        let zero = Point::from((0.0, 0.0));
        match *self {
            Effect::Open => {
                let e = ease_out_expo(t);
                Look {
                    alpha: e as f32,
                    scale: (lerp(OPEN_SCALE_X, 1.0, e), lerp(OPEN_SCALE_Y, 1.0, e)),
                    pivot: Point::from((center.x, frame.loc.y + frame.size.h)),
                    offset: zero,
                }
            }
            Effect::OpenDialog => {
                let e = ease_out_quad(t);
                Look {
                    alpha: e as f32,
                    scale: (1.0, e),
                    pivot: center,
                    offset: zero,
                }
            }
            Effect::Close => {
                let e = ease_out_quad(t);
                let scale = lerp(1.0, CLOSE_SCALE, e);
                Look {
                    alpha: (1.0 - e) as f32,
                    scale: (scale, scale),
                    pivot: center,
                    offset: zero,
                }
            }
            Effect::CloseDialog => {
                let e = ease_out_quad(t);
                Look {
                    alpha: 1.0,
                    scale: (1.0, 1.0 - e),
                    pivot: center,
                    offset: zero,
                }
            }
            Effect::Minimize { target } => {
                let e = ease_out_expo(t);
                Look {
                    alpha: (1.0 - e) as f32,
                    scale: (1.0 - e, 1.0 - e),
                    pivot: frame.loc,
                    offset: Point::from(((target.x - frame.loc.x) * e, (target.y - frame.loc.y) * e)),
                }
            }
            Effect::Unminimize { source } => {
                let e = ease_out_expo(t);
                Look {
                    alpha: e as f32,
                    scale: (e, e),
                    pivot: frame.loc,
                    offset: Point::from(((source.x - frame.loc.x) * (1.0 - e), (source.y - frame.loc.y) * (1.0 - e))),
                }
            }
            Effect::Resize { from } => {
                let e = ease_out_quad(t);
                let from = from.to_f64();
                let ratio = |old: f64, new: f64| if new > 0.0 { old / new } else { 1.0 };
                Look {
                    alpha: 1.0,
                    scale: (
                        lerp(ratio(from.size.w, frame.size.w), 1.0, e),
                        lerp(ratio(from.size.h, frame.size.h), 1.0, e),
                    ),
                    pivot: frame.loc,
                    offset: Point::from(((from.loc.x - frame.loc.x) * (1.0 - e), (from.loc.y - frame.loc.y) * (1.0 - e))),
                }
            }
            Effect::Shrink { start_scale, anchor } => {
                let e = ease_out_quad(t);
                Look {
                    alpha: 1.0,
                    scale: (lerp(start_scale.0, 1.0, e), lerp(start_scale.1, 1.0, e)),
                    pivot: Point::from((
                        frame.loc.x + frame.size.w * anchor.0,
                        frame.loc.y + frame.size.h * anchor.1,
                    )),
                    offset: zero,
                }
            }
            Effect::ResizeGhost { to } => {
                let e = ease_out_quad(t);
                let to = to.to_f64();
                let ratio = |new: f64, old: f64| if old > 0.0 { new / old } else { 1.0 };
                Look {
                    alpha: (1.0 - e) as f32,
                    scale: (
                        lerp(1.0, ratio(to.size.w, frame.size.w), e),
                        lerp(1.0, ratio(to.size.h, frame.size.h), e),
                    ),
                    pivot: frame.loc,
                    offset: Point::from(((to.loc.x - frame.loc.x) * e, (to.loc.y - frame.loc.y) * e)),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Running {
    pub effect: Effect,
    pub start: Instant,
    pub duration: Duration,
}

impl Running {
    pub fn new(effect: Effect, start: Instant, speed: f64) -> Self {
        Self {
            effect,
            start,
            duration: effect.duration(speed),
        }
    }

    pub fn finished(&self, now: Instant) -> bool {
        progress(self.start, self.duration, now) >= 1.0
    }

    pub fn look(&self, frame: Rectangle<i32, Logical>, now: Instant) -> Look {
        self.effect.look(frame, progress(self.start, self.duration, now))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dim {
    pub dimmed: bool,
    pub start: Instant,
    pub from: f32,
}

impl Dim {
    pub fn level(&self, now: Instant) -> f32 {
        let (duration, target) = if self.dimmed { (DIM_WINDOW, 1.0) } else { (UNDIM_WINDOW, 0.0) };
        let e = ease_out_quad(progress(self.start, duration, now)) as f32;
        self.from + (target - self.from) * e
    }

    pub fn toward(&self, dimmed: bool, now: Instant, animate: bool) -> Self {
        if dimmed == self.dimmed {
            return *self;
        }
        Self {
            dimmed,
            start: now,
            from: if animate { self.level(now) } else if dimmed { 1.0 } else { 0.0 },
        }
    }
}

pub fn fade_in(start: Instant, duration: Duration, now: Instant) -> f32 {
    ease_out_quad(progress(start, duration, now)) as f32
}

#[cfg(test)]
#[path = "../../tests/animation.rs"]
mod tests;
