//! `WorkingOrb`: a tiny animated Wayland layer-shell overlay.
//!
//! * `Layer::Overlay`, anchored `TOP | LEFT`, `exclusive_zone = 0`,
//!   `KeyboardInteractivity::None`: floats above every workspace without reserving
//!   space, disturbing COSMIC tiling or stealing focus.
//! * Dragging: pointer `Press` -> `Move` -> `Release` inside an [`iced`] `Canvas`
//!   translates into `set_margin` updates on the layer surface.
//! * Breathing glow ring drawn on the canvas; the animation tick subscription only
//!   exists while the orb is shown *and* work is in flight (0% CPU otherwise).

use cosmic::iced::mouse;
use cosmic::iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use cosmic::iced::{Color, Point, Rectangle, Vector};

/// Logical size of the orb surface (the visible disc is smaller; the rest is glow).
pub const ORB_SURFACE: u32 = 64;
/// Total pointer travel (logical px) below which a press/release counts as a click.
const CLICK_SLOP: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrbStatus {
    Working,
    NeedsConsent,
    Done,
    Failed,
}

impl OrbStatus {
    pub fn animated(self) -> bool {
        matches!(self, OrbStatus::Working | OrbStatus::NeedsConsent)
    }

    fn color(self) -> Color {
        match self {
            OrbStatus::Working => Color::from_rgb8(0x7c, 0x5c, 0xff),
            OrbStatus::NeedsConsent => Color::from_rgb8(0xff, 0xb0, 0x20),
            OrbStatus::Done => Color::from_rgb8(0x2e, 0xc2, 0x7e),
            OrbStatus::Failed => Color::from_rgb8(0xe5, 0x48, 0x4d),
        }
    }
}

/// Messages emitted by the orb canvas. Deltas are in surface-local logical pixels.
#[derive(Debug, Clone, Copy)]
pub enum OrbEvent {
    Drag(Vector),
    Released { click: bool },
}

/// Pure geometry of the orb position on screen (layer-shell margins from TOP/RIGHT).
/// Anchoring to TOP | RIGHT ensures the orb is always visible regardless of resolution or HiDPI scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbPosition {
    pub top: f32,
    pub right: f32,
}

impl Default for OrbPosition {
    fn default() -> Self {
        Self {
            top: 64.0,
            right: 24.0,
        }
    }
}

impl OrbPosition {
    /// Apply a drag delta, clamped so the orb never leaves the visible screen area.
    pub fn apply(&mut self, delta: Vector, screen: Option<(f32, f32)>) {
        self.top = (self.top + delta.y).max(0.0);
        self.right = (self.right - delta.x).max(0.0);
        if let Some((w, h)) = screen {
            let s = ORB_SURFACE as f32;
            self.right = self.right.min((w - s).max(0.0));
            self.top = self.top.min((h - s).max(0.0));
        }
    }

    /// Returns `(top, right)` margins for `set_margin(id, top, right, 0, 0)`.
    pub fn margins(&self) -> (i32, i32) {
        (self.top.round() as i32, self.right.round() as i32)
    }
}

/// Canvas program; `phase` in `[0, 1)` drives the breathing animation.
pub struct OrbCanvas {
    pub status: OrbStatus,
    pub phase: f32,
}

#[derive(Default)]
pub struct DragState {
    anchor: Option<Point>,
    travel: f32,
}

impl<Message> canvas::Program<Message, cosmic::Theme, cosmic::Renderer> for OrbCanvas
where
    Message: From<OrbEvent>,
{
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Mouse(ev) = event else {
            return None;
        };
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let p = cursor.position_in(bounds)?;
                state.anchor = Some(p);
                state.travel = 0.0;
                Some(canvas::Action::capture())
            }
            mouse::Event::CursorMoved { .. } => {
                let anchor = state.anchor?;
                // While a button is held the compositor keeps an implicit grab, so the
                // pointer stays reported relative to this surface even outside it.
                let p = cursor.position_from(bounds.position()).or(cursor.position())?;
                let delta = p - anchor;
                if delta.x.abs() < 0.5 && delta.y.abs() < 0.5 {
                    return None;
                }
                state.travel += (delta.x * delta.x + delta.y * delta.y).sqrt();
                // The surface is moved by `delta`, which brings the pointer back to
                // `anchor` in surface-local coordinates; the anchor stays fixed.
                Some(canvas::Action::publish(Message::from(OrbEvent::Drag(delta))).and_capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                state.anchor?;
                state.anchor = None;
                let click = state.travel < CLICK_SLOP;
                Some(
                    canvas::Action::publish(Message::from(OrbEvent::Released { click }))
                        .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &DragState,
        renderer: &cosmic::Renderer,
        _theme: &cosmic::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry<cosmic::Renderer>> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = frame.center();
        let base = bounds.width.min(bounds.height) / 2.0 - 12.0;
        let color = self.status.color();

        // 0..1..0 smooth breathing curve.
        let breath = if self.status.animated() {
            0.5 - 0.5 * (std::f32::consts::TAU * self.phase).cos()
        } else {
            0.35
        };

        // Soft glow: concentric rings fading outwards.
        for i in 0..4 {
            let t = i as f32 / 4.0;
            let r = base + 2.0 + t * 9.0 * (0.6 + 0.4 * breath);
            let alpha = (0.32 - t * 0.08) * (0.45 + 0.55 * breath);
            frame.stroke(
                &Path::circle(center, r),
                Stroke::default()
                    .with_width(3.0)
                    .with_color(Color { a: alpha, ..color }),
            );
        }

        // Core disc + inner highlight.
        frame.fill(&Path::circle(center, base), color);
        frame.fill(
            &Path::circle(center + Vector::new(-base * 0.25, -base * 0.25), base * 0.45),
            Color { a: 0.22, ..Color::WHITE },
        );

        // Status glyph.
        let glyph = Stroke::default().with_width(2.5).with_color(Color::WHITE);
        match self.status {
            OrbStatus::Working => {
                // Orbiting spark.
                let ang = std::f32::consts::TAU * self.phase;
                let p = center + Vector::new(ang.cos() * base * 0.55, ang.sin() * base * 0.55);
                frame.fill(&Path::circle(p, 3.0), Color::WHITE);
            }
            OrbStatus::NeedsConsent => {
                let top = center + Vector::new(0.0, -base * 0.45);
                let bot = center + Vector::new(0.0, base * 0.15);
                frame.stroke(&Path::line(top, bot), glyph);
                frame.fill(&Path::circle(center + Vector::new(0.0, base * 0.42), 1.8), Color::WHITE);
            }
            OrbStatus::Done => {
                let path = Path::new(|b| {
                    b.move_to(center + Vector::new(-base * 0.4, 0.0));
                    b.line_to(center + Vector::new(-base * 0.1, base * 0.3));
                    b.line_to(center + Vector::new(base * 0.42, -base * 0.3));
                });
                frame.stroke(&path, glyph);
            }
            OrbStatus::Failed => {
                let d = base * 0.32;
                frame.stroke(&Path::line(center + Vector::new(-d, -d), center + Vector::new(d, d)), glyph);
                frame.stroke(&Path::line(center + Vector::new(d, -d), center + Vector::new(-d, d)), glyph);
            }
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &DragState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.anchor.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_is_clamped_to_screen() {
        let mut p = OrbPosition { top: 10.0, right: 10.0 };
        p.apply(Vector::new(50.0, 5.0), Some((800.0, 600.0)));
        assert_eq!(p.margins(), (15, 0));
        p.apply(Vector::new(-5000.0, 5000.0), Some((800.0, 600.0)));
        assert_eq!(p.margins(), (600 - ORB_SURFACE as i32, 800 - ORB_SURFACE as i32));
    }

    #[test]
    fn only_in_flight_states_animate() {
        assert!(OrbStatus::Working.animated());
        assert!(OrbStatus::NeedsConsent.animated());
        assert!(!OrbStatus::Done.animated());
        assert!(!OrbStatus::Failed.animated());
    }
}
