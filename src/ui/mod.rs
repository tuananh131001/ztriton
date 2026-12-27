pub mod app;
pub mod login;
pub mod player_view;
pub mod settings_view;
pub mod text_input;

use gpui::{Hsla, RenderImage, Rgba, rgb};
use smallvec::smallvec;
use std::sync::Arc;

// Gilded Atlantis palette (Design 02).
pub fn bg() -> Hsla {
    rgb(0x061417).into()
}
pub fn surface() -> Hsla {
    rgb(0x0a1f23).into()
}
pub fn surface_hi() -> Hsla {
    rgb(0x112d33).into()
}
pub fn card_bg() -> Hsla {
    rgb(0x0d262a).into()
}
pub fn text() -> Hsla {
    rgb(0xfbf8ef).into()
}
pub fn text_dim() -> Hsla {
    rgb(0x9cb8b5).into()
}
pub fn error() -> Rgba {
    rgb(0xff8a8a)
}
pub fn accent() -> Hsla {
    rgb(0xe5c158).into()
}
pub fn accent_text() -> Hsla {
    rgb(0x161104).into()
}
pub fn badge_bg() -> Hsla {
    gpui::rgba(0xe5c15824).into()
}
pub fn badge_border() -> Hsla {
    gpui::rgba(0xe5c15861).into()
}
pub fn gold_border() -> Hsla {
    gpui::rgba(0xe5c1582e).into()
}
pub fn card_border() -> Hsla {
    gpui::rgba(0xffffff17).into()
}

/// Decode an encoded image (jpg/png/webp), downscale to `max_w`, and convert
/// to GPUI's BGRA `RenderImage`.
pub fn decode_render_image(bytes: &[u8], max_w: u32) -> anyhow::Result<Arc<RenderImage>> {
    let img = image::load_from_memory(bytes)?;
    let img = if img.width() > max_w {
        let h = u64::from(img.height()) * u64::from(max_w) / u64::from(img.width());
        let h = u32::try_from(h).unwrap_or(u32::MAX);
        img.resize_exact(max_w, h.max(1), image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut rgba = img.into_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(smallvec![image::Frame::new(rgba)])))
}

pub fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn fmt_runtime(secs: f64) -> String {
    let m = (secs.max(0.0) / 60.0).round() as u64;
    if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

/// Append a timestamped line to proof/playback/run.log (proof mode only).
pub fn proof_log(msg: impl AsRef<str>) {
    use std::io::Write;
    if !crate::proof_mode() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64();
    let line = format!("[{ts:.3}] {}\n", msg.as_ref());
    log::info!("{}", msg.as_ref());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::proof_dir().join("run.log"))
    {
        f.write_all(line.as_bytes()).log_err();
    }
}

/// Log an error that nobody can act on, instead of silently discarding it
/// (e.g. a view released before its background task finished).
pub trait LogErr {
    /// Log the error, if any, with the caller's location.
    fn log_err(self);
}

impl<T, E: std::fmt::Debug> LogErr for Result<T, E> {
    #[track_caller]
    fn log_err(self) {
        if let Err(error) = self {
            let location = std::panic::Location::caller();
            log::warn!("{}:{}: {error:?}", location.file(), location.line());
        }
    }
}

/// Magnifying-glass icon `size` points square, drawn in the current text colour.
pub fn magnifier_icon(size: f32) -> impl gpui::IntoElement {
    use gpui::{PathBuilder, Styled, canvas, point, px};
    canvas(
        |_, _, _| {},
        |bounds, (), window, _| {
            // Coordinates on a 16-unit grid scaled to the element's bounds.
            let unit = bounds.size.width / 16.;
            let at = |x: f32, y: f32| point(bounds.origin.x + unit * x, bounds.origin.y + unit * y);
            let mut path = PathBuilder::stroke(unit * 1.75);
            path.move_to(at(11.5, 6.5));
            path.arc_to(point(unit * 5., unit * 5.), px(0.), false, true, at(1.5, 6.5));
            path.arc_to(point(unit * 5., unit * 5.), px(0.), false, true, at(11.5, 6.5));
            path.move_to(at(10.2, 10.2));
            path.line_to(at(14.5, 14.5));
            match path.build() {
                Ok(path) => window.paint_path(path, window.text_style().color),
                Err(e) => log::warn!("could not draw the search icon: {e:?}"),
            }
        },
    )
    .size(px(size))
    .flex_none()
}

/// Golden trident brand mark `size` points square.
pub fn trident_icon(size: f32) -> impl gpui::IntoElement {
    use gpui::{PathBuilder, Styled, canvas, point, px};
    canvas(
        |_, _, _| {},
        |bounds, (), window, _| {
            let unit = bounds.size.width / 24.;
            let at = |x: f32, y: f32| point(bounds.origin.x + unit * x, bounds.origin.y + unit * y);
            let mut path = PathBuilder::stroke(unit * 2.0);
            path.move_to(at(12., 2.));
            path.line_to(at(12., 22.));
            path.move_to(at(6., 5.));
            path.line_to(at(6., 9.));
            path.arc_to(point(unit * 6., unit * 6.), px(0.), false, false, at(18., 9.));
            path.line_to(at(18., 5.));
            path.move_to(at(12., 2.));
            path.line_to(at(10.2, 4.8));
            path.move_to(at(12., 2.));
            path.line_to(at(13.8, 4.8));
            path.move_to(at(6., 5.));
            path.line_to(at(4.4, 7.2));
            path.move_to(at(18., 5.));
            path.line_to(at(19.6, 7.2));
            path.move_to(at(9., 19.));
            path.line_to(at(15., 19.));
            match path.build() {
                Ok(path) => window.paint_path(path, accent()),
                Err(error) => log::warn!("could not draw the trident icon: {error:?}"),
            }
        },
    )
    .size(px(size))
    .flex_none()
}

/// Atmospheric Gilded Atlantis backdrop: temple glow, fluted columns, trident watermark and waves.
pub fn atlantis_background() -> impl gpui::IntoElement {
    use gpui::{
        ParentElement, PathBuilder, Styled, canvas, div, linear_color_stop, linear_gradient, point,
        px, rgba,
    };

    let column = |right: f32, top: f32, width: f32, opacity: f32| {
        div()
            .absolute()
            .right(px(right))
            .top(px(top))
            .bottom_0()
            .w(px(width))
            .rounded_sm()
            .opacity(opacity)
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0xe5c1581a), 0.),
                linear_color_stop(rgba(0xe5c15800), 1.),
            ))
    };

    let motifs = canvas(
        |_, _, _| {},
        |bounds, (), window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if width <= 0. || height <= 0. {
                return;
            }
            let origin_x = f32::from(bounds.origin.x);
            let origin_y = f32::from(bounds.origin.y);

            let trident_scale = (width / 1400.).clamp(0.7, 1.35);
            let base_x = origin_x + width - 360. * trident_scale;
            let base_y = origin_y + (height * 0.42).max(340.);
            let at = |x: f32, y: f32| point(px(base_x + x * trident_scale), px(base_y + y * trident_scale));
            let mut trident = PathBuilder::stroke(px(2.5 * trident_scale));
            trident.move_to(at(120., 20.));
            trident.line_to(at(120., 340.));
            trident.move_to(at(55., 70.));
            trident.line_to(at(55., 140.));
            trident.arc_to(
                point(px(65. * trident_scale), px(40. * trident_scale)),
                px(0.),
                false,
                false,
                at(185., 140.),
            );
            trident.line_to(at(185., 70.));
            trident.move_to(at(120., 20.));
            trident.line_to(at(106., 46.));
            trident.move_to(at(120., 20.));
            trident.line_to(at(134., 46.));
            trident.move_to(at(55., 70.));
            trident.line_to(at(43., 92.));
            trident.move_to(at(185., 70.));
            trident.line_to(at(197., 92.));
            match trident.build() {
                Ok(path) => window.paint_path(path, rgba(0xe5c1581f)),
                Err(error) => log::warn!("could not draw the background trident: {error:?}"),
            }

            let mut draw_wave = |baseline_y: f32, amplitude: f32, stroke: f32, color: gpui::Rgba| {
                let mut wave = PathBuilder::stroke(px(stroke));
                let segments = 64usize;
                for step in 0..=segments {
                    let fraction = step as f32 / segments as f32;
                    let x = origin_x + width * fraction;
                    let angle = fraction * std::f32::consts::TAU * 4.0;
                    let y = baseline_y - angle.sin() * amplitude;
                    if step == 0 {
                        wave.move_to(point(px(x), px(y)));
                    } else {
                        wave.line_to(point(px(x), px(y)));
                    }
                }
                match wave.build() {
                    Ok(path) => window.paint_path(path, color),
                    Err(error) => log::warn!("could not draw a background wave: {error:?}"),
                }
            };
            draw_wave(origin_y + height - 64., 14., 1.5, rgba(0xe5c15829));
            draw_wave(origin_y + height - 38., 14., 1.2, rgba(0x2dd4bf1f));
        },
    )
    .absolute()
    .inset_0();

    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(bg())
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    225.,
                    linear_color_stop(rgba(0xe5c15824), 0.),
                    linear_color_stop(rgba(0x06141700), 0.58),
                )),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(linear_gradient(
                    150.,
                    linear_color_stop(rgba(0x134e4a2b), 0.),
                    linear_color_stop(rgba(0x06141700), 0.65),
                )),
        )
        .child(column(258., 60., 22., 1.0))
        .child(column(222., 60., 22., 1.0))
        .child(column(142., 100., 18., 0.6))
        .child(motifs)
}

/// Top-right control that toggles native fullscreen (also bound to ctrl-cmd-f).
pub fn fullscreen_button(id: &'static str, is_fullscreen: bool) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, rgba};
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgba(0xffffff0f))
        .border_1()
        .border_color(rgba(0xffffff1f))
        .text_sm()
        .text_color(text())
        .cursor_pointer()
        .hover(|s| s.bg(accent()).border_color(accent()).text_color(accent_text()))
        .child(if is_fullscreen { "Exit Full Screen" } else { "Full Screen" })
        .child(div().text_xs().opacity(0.7).child("⌃⌘F"))
        .on_click(|_, window, _| window.toggle_fullscreen())
}
