use crate::{catalog::APP, platform::wide, search::Hit};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, Sender},
};
use windows::{
    Win32::{
        Foundation::{RECT, SIZE},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{DeleteObject, HBITMAP, HDC, HPALETTE},
            Imaging::*,
        },
        System::Com::*,
        UI::Shell::*,
    },
    core::*,
};
use windows_numerics::Vector2;
type Color = u32;
pub fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 255) as f32 / 255.,
        g: ((rgb >> 8) & 255) as f32 / 255.,
        b: (rgb & 255) as f32 / 255.,
        a,
    }
}
pub struct Canvas {
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    wic: IWICImagingFactory,
    formats: HashMap<(u8, u8), IDWriteTextFormat>,
    cache: HashMap<String, ID2D1Bitmap>,
    pending: HashSet<String>,
    tx: Sender<String>,
    rx: Receiver<(String, Icon)>,
}
struct Icon(usize);
impl Drop for Icon {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                let _ = DeleteObject(HBITMAP(self.0 as _).into());
            }
        }
    }
}
fn request_icons(hwnd: usize, requests: Receiver<String>, reply: Sender<(String, Icon)>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        while let Ok(path) = requests.recv() {
            let icon = SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(
                PCWSTR(wide(&path).as_ptr()),
                None,
            )
            .and_then(|f| {
                f.GetImage(
                    SIZE { cx: 48, cy: 48 },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                )
            });
            if reply
                .send((path, Icon(icon.map(|v| v.0 as usize).unwrap_or(0))))
                .is_err()
            {
                break;
            }
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                hwnd as _,
                crate::worker::UPDATE,
                0,
                0,
            );
        }
        CoUninitialize()
    }
}
impl Canvas {
    pub fn new(hwnd: usize) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                ..Default::default()
            })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&color(0, 1.), None)?;
            let write = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let (tx, requests) = mpsc::channel();
            let (reply, rx) = mpsc::channel();
            std::thread::spawn(move || request_icons(hwnd, requests, reply));
            Ok(Self {
                rt,
                brush,
                write,
                wic,
                formats: HashMap::new(),
                cache: HashMap::new(),
                pending: HashSet::new(),
                tx,
                rx,
            })
        }
    }
    pub fn begin(
        &mut self,
        dc: *mut std::ffi::c_void,
        w: i32,
        h: i32,
        dpi: f32,
        bg: Color,
        a: f32,
    ) -> Result<()> {
        unsafe {
            self.rt.BindDC(
                HDC(dc),
                &RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
            )?;
            self.rt.SetDpi(dpi, dpi);
            self.rt.BeginDraw();
            self.rt.Clear(Some(&color(bg, a)));
            while let Ok((path, ico)) = self.rx.try_recv() {
                if ico.0 == 0 {
                    continue;
                }
                if let Ok(bmp) = self
                    .wic
                    .CreateBitmapFromHBITMAP(
                        HBITMAP(ico.0 as _),
                        HPALETTE::default(),
                        WICBitmapUsePremultipliedAlpha,
                    )
                    .and_then(|b| self.rt.CreateBitmapFromWicBitmap(&b, None))
                {
                    if self.cache.len() >= 80 {
                        self.cache.clear();
                        self.pending.clear()
                    }
                    self.cache.insert(path, bmp);
                }
            }
            Ok(())
        }
    }
    pub fn end(&self) -> Result<()> {
        unsafe { self.rt.EndDraw(None, None) }
    }
    pub fn icon(&mut self, h: &Hit, x: f32, y: f32) -> bool {
        // Only ask the shell for icons from the Windows applications list.
        // Previewing an arbitrary shortcut can resolve external icon resources.
        if h.kind != APP {
            return false;
        }
        if let Some(bmp) = self.cache.get(&h.path) {
            unsafe {
                self.rt.DrawBitmap(
                    bmp,
                    Some(&rect(x, y, 32., 32.)),
                    1.,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                )
            }
            return true;
        }
        if self.pending.len() < 120 && self.pending.insert(h.path.clone()) {
            let _ = self.tx.send(h.path.clone());
        }
        false
    }
    pub fn fill(&self, r: D2D_RECT_F, radius: f32, c: Color, a: f32) {
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            )
        }
    }
    pub fn border(&self, r: D2D_RECT_F, radius: f32, c: Color, a: f32) {
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
                1.,
                None,
            )
        }
    }
    pub fn lens(&self, x: f32, y: f32, c: Color) {
        unsafe {
            self.brush.SetColor(&color(c, 1.));
            self.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { X: x, Y: y },
                    radiusX: 9.,
                    radiusY: 9.,
                },
                &self.brush,
                2.2,
                None,
            );
            self.rt.DrawLine(
                Vector2 {
                    X: x + 6.5,
                    Y: y + 6.5,
                },
                Vector2 {
                    X: x + 14.,
                    Y: y + 14.,
                },
                &self.brush,
                2.5,
                None,
            )
        }
    }
    fn font(&mut self, size: u8, style: u8) -> Result<IDWriteTextFormat> {
        if let Some(f) = self.formats.get(&(size, style)) {
            return Ok(f.clone());
        }
        unsafe {
            let f = self.write.CreateTextFormat(
                if style == 2 {
                    w!("Segoe Fluent Icons")
                } else {
                    w!("Segoe UI Variable Text")
                },
                None,
                if style == 1 {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size as f32,
                w!("en-US"),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if style == 2 {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?
            }
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            let ellipsis = self.write.CreateEllipsisTrimmingSign(&f)?;
            f.SetTrimming(&trim, &ellipsis)?;
            self.formats.insert((size, style), f.clone());
            Ok(f)
        }
    }
    pub fn text(&mut self, s: &str, r: D2D_RECT_F, size: u8, style: u8, c: Color) {
        if let Ok(f) = self.font(size, style) {
            unsafe {
                self.brush.SetColor(&color(c, 1.));
                self.rt.DrawText(
                    &s.encode_utf16().collect::<Vec<_>>(),
                    &f,
                    &r,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
    pub fn measure(&mut self, s: &str, size: u8, style: u8) -> f32 {
        let Ok(f) = self.font(size, style) else {
            return 0.;
        };
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            if let Ok(l) =
                self.write
                    .CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(), &f, 32000., 60.)
            {
                let _ = l.GetMetrics(&mut m);
            }
            m.widthIncludingTrailingWhitespace
        }
    }
}
