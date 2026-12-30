//! Use the same family for the overlay and its exported alpha mask (#6357).
use super::LINE_HEIGHT;
use crate::linux::library::library;
use std::ffi::{c_char, c_double, c_int, c_void};

pub const FAMILY: &str = "DejaVu Sans";

use super::Mask;

type Handle = *mut c_void;
library!(Pango, c"libpangocairo-1.0.so.0", {
    cairo_image_surface_create(c_int, c_int, c_int) -> Handle;
    cairo_image_surface_get_data(Handle) -> *const u8;
    cairo_image_surface_get_stride(Handle) -> c_int;
    cairo_surface_status(Handle) -> c_int;
    cairo_surface_flush(Handle);
    cairo_surface_destroy(Handle);
    cairo_create(Handle) -> Handle;
    cairo_destroy(Handle);
    cairo_move_to(Handle, c_double, c_double);
    pango_cairo_create_layout(Handle) -> Handle;
    pango_cairo_show_layout(Handle, Handle);
    pango_layout_set_text(Handle, *const c_char, c_int);
    pango_layout_get_pixel_size(Handle, *mut c_int, *mut c_int);
    pango_layout_set_font_description(Handle, Handle);
    pango_font_description_new() -> Handle;
    pango_font_description_set_family(Handle, *const c_char);
    pango_font_description_set_weight(Handle, c_int);
    pango_font_description_set_absolute_size(Handle, c_double);
    pango_font_description_free(Handle);
    g_object_unref(Handle);
});

struct Canvas {
    api: &'static Pango,
    surface: Handle,
    cr: Handle,
    layout: Handle,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            (self.api.g_object_unref)(self.layout);
            (self.api.cairo_destroy)(self.cr);
            (self.api.cairo_surface_destroy)(self.surface);
        }
    }
}

impl Canvas {
    fn new(w: i32, h: i32, em: f32) -> Option<Self> {
        if !(1..=32767).contains(&w) || !(1..=32767).contains(&h) || w * h > 64 << 20 || !em.is_finite() || em <= 0. {
            return None;
        }
        let api = Pango::get()?;
        // CAIRO_FORMAT_A8 stores one byte of coverage per pixel. Pango
        // uses 1024 units per pixel for an absolute font size.
        unsafe {
            let surface = (api.cairo_image_surface_create)(2, w, h);
            if (api.cairo_surface_status)(surface) != 0 {
                (api.cairo_surface_destroy)(surface);
                return None;
            }
            let cr = (api.cairo_create)(surface);
            let layout = (api.pango_cairo_create_layout)(cr);
            let font = (api.pango_font_description_new)();
            (api.pango_font_description_set_family)(font, c"DejaVu Sans".as_ptr());
            (api.pango_font_description_set_weight)(font, 600);
            (api.pango_font_description_set_absolute_size)(font, f64::from(em) * 1024.);
            (api.pango_layout_set_font_description)(layout, font);
            (api.pango_font_description_free)(font);
            Some(Self { api, surface, cr, layout })
        }
    }

    fn line(&self, text: &str) -> Option<(i32, i32)> {
        let (mut width, mut height) = (0, 0);
        unsafe {
            (self.api.pango_layout_set_text)(self.layout, text.as_ptr().cast(), text.len().try_into().ok()?);
            (self.api.pango_layout_get_pixel_size)(self.layout, &mut width, &mut height);
        }
        Some((width, height))
    }
}

pub fn measure(text: &str, em: f32) -> Option<f32> {
    let c = Canvas::new(1, 1, em)?;
    Some(c.line(text)?.0 as f32)
}

pub fn render(text: &str, em: f32) -> Option<Mask> {
    if text.trim().is_empty() { return None; }
    let line_h = em * LINE_HEIGHT;
    let w = (measure(text, em)? + 4.).ceil() as i32;
    let h = (text.split('\n').count() as f32 * line_h + 2.).ceil() as i32;
    let c = Canvas::new(w, h, em)?;
    let api = c.api;
    for (i, line) in text.split('\n').enumerate() {
        let (_, height) = c.line(line)?;
        let y = (i as f32 * line_h + (line_h - height as f32) / 2.).round();
        unsafe {
            (api.cairo_move_to)(c.cr, 0., f64::from(y));
            (api.pango_cairo_show_layout)(c.cr, c.layout);
        }
    }
    let mut a = Vec::with_capacity((w * h) as usize);
    unsafe {
        (api.cairo_surface_flush)(c.surface);
        let data = (api.cairo_image_surface_get_data)(c.surface);
        let stride = (api.cairo_image_surface_get_stride)(c.surface);
        if data.is_null() || stride < w { return None; }
        for y in 0..h {
            a.extend_from_slice(std::slice::from_raw_parts(data.add((y * stride) as usize), w as usize));
        }
    }
    Some(Mask { w: w as u32, h: h as u32, a })
}
