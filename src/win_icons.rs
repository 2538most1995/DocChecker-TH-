//! High-density toolbar icons shared by the light and dark Windows layouts.

#![cfg(target_os = "windows")]

use iced::widget::canvas::{self, path::lyon_path::Event, Path};
use iced::widget::image::{Handle, Image};
use iced::{Color, Element, Length, Point, Size};
use std::cell::RefCell;
use std::collections::HashMap;
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    Document,
    TextLines,
    Folder,
    Refresh,
    ArrowUpRight,
    Keyboard,
    Check,
}

// The iced 0.13 software backend applies canvas translations after DPI scaling.
// Rasterize local vector paths once, then let iced position them as normal images.
// The set of icon sizes and colours is limited to the two app palettes.
type IconKey = (WinIconKind, u32, [u8; 4]);
thread_local! {
    static ICONS: RefCell<HashMap<IconKey, Handle>> = RefCell::new(HashMap::new());
}

pub fn win_icon<'a, M: 'a>(kind: WinIconKind, size: f32, color: Color) -> Element<'a, M> {
    let key = (kind, size.to_bits(), color.into_rgba8());
    let handle = ICONS.with(|cache| {
        cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| render_icon(kind, size, color))
            .clone()
    });
    Image::new(handle)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

fn skia_path(path: &Path) -> tiny_skia::Path {
    let mut builder = PathBuilder::new();
    for event in path.raw() {
        match event {
            Event::Begin { at } => builder.move_to(at.x, at.y),
            Event::Line { to, .. } => builder.line_to(to.x, to.y),
            Event::Quadratic { ctrl, to, .. } => builder.quad_to(ctrl.x, ctrl.y, to.x, to.y),
            Event::Cubic {
                ctrl1, ctrl2, to, ..
            } => {
                builder.cubic_to(ctrl1.x, ctrl1.y, ctrl2.x, ctrl2.y, to.x, to.y);
            }
            Event::End { close: true, .. } => builder.close(),
            Event::End { .. } => {}
        }
    }
    builder.finish().expect("non-empty app icon")
}

fn pt(s: f32, x: f32, y: f32) -> Point {
    Point::new(x * s / 24.0, y * s / 24.0)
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

fn render_icon(kind: WinIconKind, s: f32, color: Color) -> Handle {
    let pixels = (s * 3.0).ceil() as u32;
    let scale = pixels as f32 / s;
    let transform = Transform::from_scale(scale, scale);
    let mut bitmap = Pixmap::new(pixels, pixels).expect("fixed app icon size");
    let [r, g, b, a] = color.into_rgba8();
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);

    let sw = (s / 16.0 * 1.55).clamp(1.25, 2.2);
    let mut draw = |path: &Path, width: f32| {
        let path = skia_path(path);
        if width == 0.0 {
            bitmap.fill_path(&path, &paint, FillRule::Winding, transform, None);
        } else {
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            bitmap.stroke_path(&path, &paint, &stroke, transform, None);
        }
    };
    match kind {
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
            draw(&body, 0.0);
            let needle = Path::new(|b| {
                b.move_to(pt(s, 9.3, 14.7));
                b.line_to(pt(s, 4.2, 19.8));
            });
            draw(&needle, sw * 1.05);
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
            draw(&pin, sw);
            let slash = Path::new(|b| {
                b.move_to(pt(s, 4.0, 4.0));
                b.line_to(pt(s, 20.0, 20.0));
            });
            draw(&slash, sw);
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
            draw(&p, sw);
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
            draw(&p, sw);
        }
        WinIconKind::Moon => {
            // Smooth crescent moon
            let p = Path::new(|b| {
                add_arc(b, s, 12.2, 12.2, 7.2, 55.0, 295.0, true);
                add_arc(b, s, 15.8, 9.6, 5.6, 250.0, 105.0, false);
                b.close();
            });
            draw(&p, sw);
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
            draw(&p, sw);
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
            draw(&p, sw);
        }
        WinIconKind::Close => {
            let p = Path::new(|b| {
                b.move_to(pt(s, 6.2, 6.2));
                b.line_to(pt(s, 17.8, 17.8));
                b.move_to(pt(s, 17.8, 6.2));
                b.line_to(pt(s, 6.2, 17.8));
            });
            draw(&p, sw);
        }
        WinIconKind::Back => {
            let p = Path::new(|b| {
                b.move_to(pt(s, 15.0, 5.5));
                b.line_to(pt(s, 8.5, 12.0));
                b.line_to(pt(s, 15.0, 18.5));
            });
            draw(&p, sw * 1.15);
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
            draw(&star1, 0.0);
            let star2 = Path::new(|b| {
                b.move_to(pt(s, 18.2, 13.5));
                b.quadratic_curve_to(pt(s, 18.4, 16.8), pt(s, 21.4, 17.0));
                b.quadratic_curve_to(pt(s, 18.4, 17.2), pt(s, 18.2, 20.5));
                b.quadratic_curve_to(pt(s, 18.0, 17.2), pt(s, 15.0, 17.0));
                b.quadratic_curve_to(pt(s, 18.0, 16.8), pt(s, 18.2, 13.5));
                b.close();
            });
            draw(&star2, 0.0);
        }
        WinIconKind::Document => {
            let page = Path::new(|b| {
                b.move_to(pt(s, 11.5, 21.0));
                b.line_to(pt(s, 5.5, 21.0));
                b.quadratic_curve_to(pt(s, 3.5, 21.0), pt(s, 3.5, 19.0));
                b.line_to(pt(s, 3.5, 4.0));
                b.quadratic_curve_to(pt(s, 3.5, 2.0), pt(s, 5.5, 2.0));
                b.line_to(pt(s, 17.0, 2.0));
                b.quadratic_curve_to(pt(s, 19.0, 2.0), pt(s, 19.0, 4.0));
                b.line_to(pt(s, 19.0, 11.0));
                b.move_to(pt(s, 7.0, 7.0));
                b.line_to(pt(s, 15.0, 7.0));
                b.move_to(pt(s, 7.0, 10.0));
                b.line_to(pt(s, 12.0, 10.0));
                b.circle(pt(s, 16.0, 16.5), 3.8 * s / 24.0);
                b.move_to(pt(s, 18.6, 19.1));
                b.line_to(pt(s, 21.6, 22.1));
            });
            draw(&page, sw);
        }
        WinIconKind::TextLines => {
            let lines = Path::new(|b| {
                for (y, end) in [(5.0, 21.0), (10.0, 16.0), (15.0, 21.0), (20.0, 13.0)] {
                    b.move_to(pt(s, 3.0, y));
                    b.line_to(pt(s, end, y));
                }
            });
            draw(&lines, sw);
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
            draw(&p, sw);
        }
        WinIconKind::Refresh => {
            let p = Path::new(|b| {
                add_arc(b, s, 12.0, 12.0, 7.2, -55.0, 235.0, true);
                // Arrowhead at top-right (-55 deg)
                b.move_to(pt(s, 16.6, 4.4));
                b.line_to(pt(s, 16.4, 8.6));
                b.line_to(pt(s, 12.4, 7.8));
            });
            draw(&p, sw);
        }
        WinIconKind::ArrowUpRight => {
            let p = Path::new(|b| {
                b.move_to(pt(s, 6.5, 17.5));
                b.line_to(pt(s, 17.2, 6.8));
                b.move_to(pt(s, 9.5, 6.8));
                b.line_to(pt(s, 17.2, 6.8));
                b.line_to(pt(s, 17.2, 14.5));
            });
            draw(&p, sw * 1.1);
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
            draw(&p, sw);
        }
        WinIconKind::Check => {
            let p = Path::new(|b| {
                b.move_to(pt(s, 5.5, 12.5));
                b.line_to(pt(s, 10.0, 17.0));
                b.line_to(pt(s, 18.8, 7.2));
            });
            draw(&p, sw * 1.35);
        }
    }

    // tiny-skia stores premultiplied pixels. Keep the original RGB on the
    // antialiased edge, since iced premultiplies image data on import.
    let mut rgba = bitmap.take();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[..3].copy_from_slice(&[r, g, b]);
    }
    Handle::from_rgba(pixels, pixels, rgba)
}
