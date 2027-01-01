//! Crisp Pure-Rust SF-Symbol-Style Vector Icons for Windows UI (`iced::widget::canvas`)
//!
//! วาดด้วย `tiny-skia` vector paths ความละเอียดสูง ไม่พึ่งฟอนต์ระบบ ไม่มีวันขึ้นกล่องสี่เหลี่ยม (□)
//! คมชัดทุก DPI (100% / 125% / 150% / 200%) และสอดคล้องกับไอคอนของ macOS AppKit 1-ต่อ-1

#![cfg(target_os = "windows")]

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinIconKind {
    Pin,
    PinSlash,
    Share,
    Clipboard,
    Moon,
    Sun,
    Gear,
    Close,
    Back,
    Sparkles,
    Folder,
    Refresh,
    ArrowUpRight,
    Keyboard,
    Check,
}

#[derive(Debug, Clone, Copy)]
struct IconProgram {
    kind: WinIconKind,
    color: Color,
}

pub fn win_icon<'a, M: 'a>(kind: WinIconKind, size: f32, color: Color) -> Element<'a, M> {
    canvas::Canvas::new(IconProgram { kind, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

fn pt(s: f32, x: f32, y: f32) -> Point {
    Point::new(x * s / 24.0, y * s / 24.0)
}

fn stroke(color: Color, width: f32) -> Stroke<'static> {
    Stroke::default()
        .with_color(color)
        .with_width(width)
        .with_line_cap(LineCap::Round)
        .with_line_join(LineJoin::Round)
}

fn add_arc(
    b: &mut canvas::path::Builder,
    s: f32,
    cx: f32,
    cy: f32,
    r: f32,
    start_deg: f32,
    end_deg: f32,
    move_first: bool,
) {
    let steps = 20;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let deg = start_deg + (end_deg - start_deg) * t;
        let rad = deg.to_radians();
        let p = pt(s, cx + r * rad.cos(), cy + r * rad.sin());
        if i == 0 && move_first {
            b.move_to(p);
        } else {
            b.line_to(p);
        }
    }
}

impl<M> canvas::Program<M> for IconProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height);
        let sw = (s / 16.0 * 1.55).clamp(1.25, 2.2);
        let st = stroke(self.color, sw);

        match self.kind {
            WinIconKind::Pin => {
                // Classic diagonal thumbtack (matching SF Symbol pin.fill)
                let body = Path::new(|b| {
                    b.move_to(pt(s, 14.5, 4.0));
                    b.line_to(pt(s, 20.0, 9.5));
                    b.line_to(pt(s, 18.2, 11.3));
                    b.line_to(pt(s, 16.8, 10.6));
                    b.line_to(pt(s, 13.4, 14.0));
                    b.line_to(pt(s, 14.1, 16.4));
                    b.line_to(pt(s, 12.6, 17.9));
                    b.line_to(pt(s, 6.1, 11.4));
                    b.line_to(pt(s, 7.6, 9.9));
                    b.line_to(pt(s, 10.0, 10.6));
                    b.line_to(pt(s, 13.4, 7.2));
                    b.line_to(pt(s, 12.7, 5.8));
                    b.close();
                });
                frame.fill(&body, self.color);
                let needle = Path::new(|b| {
                    b.move_to(pt(s, 9.3, 14.7));
                    b.line_to(pt(s, 4.2, 19.8));
                });
                frame.stroke(&needle, stroke(self.color, sw * 1.05));
            }
            WinIconKind::PinSlash => {
                // Outlined thumbtack + slash (matching SF Symbol pin.slash)
                let pin = Path::new(|b| {
                    b.move_to(pt(s, 14.5, 4.2));
                    b.line_to(pt(s, 19.8, 9.5));
                    b.line_to(pt(s, 15.2, 12.0));
                    b.line_to(pt(s, 13.5, 16.5));
                    b.line_to(pt(s, 7.5, 10.5));
                    b.line_to(pt(s, 12.0, 8.8));
                    b.close();
                    b.move_to(pt(s, 9.5, 14.5));
                    b.line_to(pt(s, 4.5, 19.5));
                });
                frame.stroke(&pin, st);
                let slash = Path::new(|b| {
                    b.move_to(pt(s, 4.0, 4.0));
                    b.line_to(pt(s, 20.0, 20.0));
                });
                frame.stroke(&slash, st);
            }
            WinIconKind::Share => {
                // macOS square.and.arrow.up
                let p = Path::new(|b| {
                    // Up arrow
                    b.move_to(pt(s, 12.0, 14.5));
                    b.line_to(pt(s, 12.0, 3.8));
                    b.move_to(pt(s, 8.3, 7.4));
                    b.line_to(pt(s, 12.0, 3.7));
                    b.line_to(pt(s, 15.7, 7.4));
                    // Open top tray
                    b.move_to(pt(s, 8.0, 10.5));
                    b.line_to(pt(s, 6.0, 10.5));
                    b.line_to(pt(s, 6.0, 19.5));
                    b.line_to(pt(s, 18.0, 19.5));
                    b.line_to(pt(s, 18.0, 10.5));
                    b.line_to(pt(s, 16.0, 10.5));
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Clipboard => {
                // macOS doc.on.clipboard
                let p = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(s, 8.5, 3.2),
                        Size::new(7.0 * s / 24.0, 3.4 * s / 24.0),
                        (1.6 * s / 24.0).into(),
                    );
                    b.move_to(pt(s, 8.5, 5.2));
                    b.line_to(pt(s, 6.0, 5.2));
                    b.line_to(pt(s, 6.0, 20.2));
                    b.line_to(pt(s, 18.0, 20.2));
                    b.line_to(pt(s, 18.0, 5.2));
                    b.line_to(pt(s, 15.5, 5.2));
                    b.move_to(pt(s, 9.0, 11.2));
                    b.line_to(pt(s, 15.0, 11.2));
                    b.move_to(pt(s, 9.0, 15.2));
                    b.line_to(pt(s, 13.5, 15.2));
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Moon => {
                // Smooth crescent moon
                let p = Path::new(|b| {
                    add_arc(b, s, 12.2, 12.2, 7.2, 55.0, 295.0, true);
                    add_arc(b, s, 15.8, 9.6, 5.6, 250.0, 105.0, false);
                    b.close();
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Sun => {
                let p = Path::new(|b| {
                    b.circle(pt(s, 12.0, 12.0), 4.0 * s / 24.0);
                    for i in 0..8 {
                        let rad = (i as f32 * 45.0).to_radians();
                        b.move_to(pt(s, 12.0 + 6.7 * rad.cos(), 12.0 + 6.7 * rad.sin()));
                        b.line_to(pt(s, 12.0 + 9.0 * rad.cos(), 12.0 + 9.0 * rad.sin()));
                    }
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Gear => {
                let p = Path::new(|b| {
                    b.circle(pt(s, 12.0, 12.0), 3.1 * s / 24.0);
                    b.circle(pt(s, 12.0, 12.0), 6.4 * s / 24.0);
                    for i in 0..8 {
                        let rad = (i as f32 * 45.0).to_radians();
                        b.move_to(pt(s, 12.0 + 6.5 * rad.cos(), 12.0 + 6.5 * rad.sin()));
                        b.line_to(pt(s, 12.0 + 9.0 * rad.cos(), 12.0 + 9.0 * rad.sin()));
                    }
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Close => {
                let p = Path::new(|b| {
                    b.move_to(pt(s, 6.2, 6.2));
                    b.line_to(pt(s, 17.8, 17.8));
                    b.move_to(pt(s, 17.8, 6.2));
                    b.line_to(pt(s, 6.2, 17.8));
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Back => {
                let p = Path::new(|b| {
                    b.move_to(pt(s, 15.0, 5.5));
                    b.line_to(pt(s, 8.5, 12.0));
                    b.line_to(pt(s, 15.0, 18.5));
                });
                frame.stroke(&p, stroke(self.color, sw * 1.15));
            }
            WinIconKind::Sparkles => {
                // Main 4-point star + small companion star (matching SF Symbol sparkles)
                let star1 = Path::new(|b| {
                    b.move_to(pt(s, 10.2, 3.0));
                    b.quadratic_curve_to(pt(s, 10.6, 10.6), pt(s, 17.6, 11.2));
                    b.quadratic_curve_to(pt(s, 10.6, 11.8), pt(s, 10.2, 19.4));
                    b.quadratic_curve_to(pt(s, 9.8, 11.8), pt(s, 2.8, 11.2));
                    b.quadratic_curve_to(pt(s, 9.8, 10.6), pt(s, 10.2, 3.0));
                    b.close();
                });
                frame.fill(&star1, self.color);
                let star2 = Path::new(|b| {
                    b.move_to(pt(s, 18.2, 13.5));
                    b.quadratic_curve_to(pt(s, 18.4, 16.8), pt(s, 21.4, 17.0));
                    b.quadratic_curve_to(pt(s, 18.4, 17.2), pt(s, 18.2, 20.5));
                    b.quadratic_curve_to(pt(s, 18.0, 17.2), pt(s, 15.0, 17.0));
                    b.quadratic_curve_to(pt(s, 18.0, 16.8), pt(s, 18.2, 13.5));
                    b.close();
                });
                frame.fill(&star2, self.color);
            }
            WinIconKind::Folder => {
                let p = Path::new(|b| {
                    b.move_to(pt(s, 3.5, 6.2));
                    b.line_to(pt(s, 9.2, 6.2));
                    b.line_to(pt(s, 11.2, 8.6));
                    b.line_to(pt(s, 20.5, 8.6));
                    b.line_to(pt(s, 20.5, 18.6));
                    b.line_to(pt(s, 3.5, 18.6));
                    b.close();
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Refresh => {
                let p = Path::new(|b| {
                    add_arc(b, s, 12.0, 12.0, 7.2, -55.0, 235.0, true);
                    // Arrowhead at top-right (-55 deg)
                    b.move_to(pt(s, 16.6, 4.4));
                    b.line_to(pt(s, 16.4, 8.6));
                    b.line_to(pt(s, 12.4, 7.8));
                });
                frame.stroke(&p, st);
            }
            WinIconKind::ArrowUpRight => {
                let p = Path::new(|b| {
                    b.move_to(pt(s, 6.5, 17.5));
                    b.line_to(pt(s, 17.2, 6.8));
                    b.move_to(pt(s, 9.5, 6.8));
                    b.line_to(pt(s, 17.2, 6.8));
                    b.line_to(pt(s, 17.2, 14.5));
                });
                frame.stroke(&p, stroke(self.color, sw * 1.1));
            }
            WinIconKind::Keyboard => {
                let p = Path::new(|b| {
                    b.rounded_rectangle(
                        pt(s, 2.8, 6.2),
                        Size::new(18.4 * s / 24.0, 11.6 * s / 24.0),
                        (2.4 * s / 24.0).into(),
                    );
                    for x in [6.5, 10.2, 13.8, 17.5] {
                        b.move_to(pt(s, x - 0.6, 10.2));
                        b.line_to(pt(s, x + 0.6, 10.2));
                    }
                    b.move_to(pt(s, 7.5, 14.2));
                    b.line_to(pt(s, 16.5, 14.2));
                });
                frame.stroke(&p, st);
            }
            WinIconKind::Check => {
                let p = Path::new(|b| {
                    b.move_to(pt(s, 5.5, 12.5));
                    b.line_to(pt(s, 10.0, 17.0));
                    b.line_to(pt(s, 18.8, 7.2));
                });
                frame.stroke(&p, stroke(self.color, sw * 1.35));
            }
        }

        vec![frame.into_geometry()]
    }
}
