//! DirectWrite masks, kept independent of the rendering backend. No font is
//! installed, even temporarily; DirectWrite uses the very same face as egui.
use eframe::egui::{Color32, FontData};
use std::mem::ManuallyDrop;
use windows::Win32::Graphics::{DirectWrite::*, Gdi::HMONITOR};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, FE_FONTSMOOTHINGCLEARTYPE, SPI_GETFONTSMOOTHING,
    SPI_GETFONTSMOOTHINGTYPE,
};

pub(super) type Face = IDWriteFontFace;

pub(super) struct Mask {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgb: Vec<[u8; 3]>,
}

pub(super) struct Raster {
    factory: IDWriteFactory5,
    loader: IDWriteInMemoryFontFileLoader,
    params: IDWriteRenderingParams,
    bgr: bool,
}

impl Drop for Raster {
    fn drop(&mut self) {
        // A Raster is constructed only after successful registration.
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.loader);
        }
    }
}

impl Raster {
    pub(super) fn enabled() -> bool {
        let mut on = 0i32;
        let mut kind = 0u32;
        // The two read-only calls write a BOOL and a UINT, respectively.
        unsafe {
            SystemParametersInfoW(SPI_GETFONTSMOOTHING, 0, (&raw mut on).cast(), 0) != 0
                && on != 0
                && SystemParametersInfoW(SPI_GETFONTSMOOTHINGTYPE, 0, (&raw mut kind).cast(), 0)
                    != 0
                && kind == FE_FONTSMOOTHINGCLEARTYPE
        }
    }

    pub(super) fn new(monitor: isize) -> Option<Self> {
        if !Self::enabled() {
            return None;
        }
        unsafe {
            let factory =
                DWriteCreateFactory::<IDWriteFactory5>(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let params = Self::parameters(&factory, monitor)?;
            Self::with_params(factory, params)
        }
    }

    fn parameters(factory: &IDWriteFactory5, monitor: isize) -> Option<IDWriteRenderingParams> {
        // Windows owns the monitor. DirectWrite copies its calibration data.
        unsafe {
            if monitor == 0 {
                factory.CreateRenderingParams()
            } else {
                factory.CreateMonitorRenderingParams(HMONITOR(monitor as _))
            }
            .ok()
        }
    }

    pub(super) fn matches_display(&self, monitor: isize) -> bool {
        if !Self::enabled() {
            return false;
        }
        let Some(now) = Self::parameters(&self.factory, monitor) else {
            return false;
        };
        // Compare the values, since Windows can return a new COM object.
        unsafe {
            now.GetGamma() == self.params.GetGamma()
                && now.GetEnhancedContrast() == self.params.GetEnhancedContrast()
                && now.GetClearTypeLevel() == self.params.GetClearTypeLevel()
                && now.GetPixelGeometry() == self.params.GetPixelGeometry()
                && now.GetRenderingMode() == self.params.GetRenderingMode()
        }
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Option<Self> {
        // CI may be a headless machine. Exercise the native renderer without
        // touching the user or runner's display settings.
        unsafe {
            let factory =
                DWriteCreateFactory::<IDWriteFactory5>(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let params = IDWriteFactory::CreateCustomRenderingParams(
                &factory,
                1.8,
                0.5,
                1.0,
                DWRITE_PIXEL_GEOMETRY_RGB,
                DWRITE_RENDERING_MODE_NATURAL,
            )
            .ok()?;
            Self::with_params(factory, params)
        }
    }

    fn with_params(factory: IDWriteFactory5, params: IDWriteRenderingParams) -> Option<Self> {
        unsafe {
            let bgr = match params.GetPixelGeometry() {
                DWRITE_PIXEL_GEOMETRY_RGB => false,
                DWRITE_PIXEL_GEOMETRY_BGR => true,
                _ => return None,
            };
            if params.GetClearTypeLevel() <= 0.0 {
                return None;
            }
            let loader = factory.CreateInMemoryFontFileLoader().ok()?;
            factory.RegisterFontFileLoader(&loader).ok()?;
            Some(Self {
                factory,
                loader,
                params,
                bgr,
            })
        }
    }

    pub(super) fn face(&self, data: &FontData) -> Option<Face> {
        unsafe {
            // A null owner asks DirectWrite to copy the bytes. The caller's
            // FontData can be released immediately after this call.
            let file = self
                .loader
                .CreateInMemoryFontFileReference(
                    &self.factory,
                    data.font.as_ptr().cast(),
                    data.font.len().try_into().ok()?,
                    None,
                )
                .ok()?;
            let mut supported = Default::default();
            let mut file_type = DWRITE_FONT_FILE_TYPE_UNKNOWN;
            let mut face_type = DWRITE_FONT_FACE_TYPE_UNKNOWN;
            let mut count = 0;
            file.Analyze(
                &mut supported,
                &mut file_type,
                Some(&mut face_type),
                &mut count,
            )
            .ok()?;
            if !supported.as_bool() || data.index >= count {
                return None;
            }
            self.factory
                .CreateFontFace(
                    face_type,
                    &[Some(file)],
                    data.index,
                    DWRITE_FONT_SIMULATIONS_NONE,
                )
                .ok()
        }
    }

    pub(super) fn glyph(&self, face: &Face, ch: char, em_px: f32, color: Color32) -> Option<Mask> {
        if !(1.0..=512.0).contains(&em_px) {
            return None;
        }
        unsafe {
            let mut glyph = 0;
            face.GetGlyphIndices(&(ch as u32), 1, &mut glyph).ok()?;
            if glyph == 0 {
                return None;
            }
            // Choose vertical hinting the same way DirectWrite would for
            // this size, while preserving egui's natural advances and layout.
            let mode = match face.GetRecommendedRenderingMode(
                em_px,
                1.0,
                DWRITE_MEASURING_MODE_NATURAL,
                &self.params,
            ) {
                Ok(DWRITE_RENDERING_MODE_NATURAL) => DWRITE_RENDERING_MODE1_NATURAL,
                _ => DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
            };
            let run = DWRITE_GLYPH_RUN {
                fontFace: ManuallyDrop::new(Some(face.clone())),
                fontEmSize: em_px,
                glyphCount: 1,
                glyphIndices: &glyph,
                ..Default::default()
            };
            let analysis = self.factory.CreateGlyphRunAnalysis(
                &run,
                None,
                mode,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DEFAULT,
                DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                0.0,
                0.0,
            );
            // DWRITE_GLYPH_RUN is a C struct; its COM field has no automatic
            // destructor. Release our extra reference even on API failure.
            drop(ManuallyDrop::into_inner(run.fontFace));
            let analysis = analysis.ok()?;
            let texture = DWRITE_TEXTURE_CLEARTYPE_3x1;
            let rect = analysis.GetAlphaTextureBounds(texture).ok()?;
            let width = rect.right.checked_sub(rect.left)?;
            let height = rect.bottom.checked_sub(rect.top)?;
            // Reject pathological or empty bounds before allocating.
            if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
                return None;
            }
            let (width, height) = (width as usize, height as usize);
            let mut rgb = vec![[0u8; 3]; width * height];
            analysis
                .CreateAlphaTexture(texture, &rect, rgb.as_flattened_mut())
                .ok()?;
            let (mut gamma, mut contrast, mut level) = (0., 0., 0.);
            analysis
                .GetAlphaBlendParams(&self.params, &mut gamma, &mut contrast, &mut level)
                .ok()?;
            if level <= 0.0 {
                return None;
            }
            correct(&mut rgb, color, self.bgr, gamma, contrast, level);
            Some(Mask {
                left: rect.left,
                top: rect.top,
                width,
                height,
                rgb,
            })
        }
    }
}

// DirectWrite's texture gives raw coverage in physical subpixel order.
// Contrast and gamma depend on *foreground* sRGB, unlike grayscale egui.
// Reference: https://github.com/microsoft/terminal/tree/main/src/renderer/atlas
// (dwrite_helpers). A cubic fit to the standard 1.0–2.2 gamma ratios keeps
// channel error below one 8-bit step without a coefficient lookup table.
fn correct(rgb: &mut [[u8; 3]], color: Color32, bgr: bool, gamma: f32, contrast: f32, level: f32) {
    let fg = [color.r(), color.g(), color.b()].map(|v| f32::from(v) / 255.);
    let brightness = fg[0] * 0.30 + fg[1] * 0.59 + fg[2] * 0.11;
    let boost = contrast * (3. - 4. * brightness).clamp(0., 1.);
    let g = gamma.clamp(1., 2.2) - 1.;
    let slope = g * (0.17148 + g * (0.05362 - g * 0.04571));
    let bias = g * (-0.78054 + g * (-0.63797 + g * 0.26966));
    let gain = g * (2.30644 + g * (-0.66575 + g * 0.11112));
    let offset = g * (-0.80107 + g * (0.63693 - g * 0.17860));
    let curve = fg.map(|c| (slope * c + bias, gain * c + offset));
    for pixel in rgb {
        if bgr {
            pixel.swap(0, 2);
        }
        let gray = f32::from(pixel[1]) / 255.;
        for (value, (m, b)) in pixel.iter_mut().zip(curve) {
            let raw = gray + level * (f32::from(*value) / 255. - gray);
            let a = raw * (1. + boost) / (1. + raw * boost);
            *value = ((a + a * (1. - a) * (m * a + b)) * 255.).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directwrite_rasterizes_bundled_cyrillic_with_subpixel_masks() {
        let raster = Raster::for_test().expect("DirectWrite in-memory loader");
        let mut data =
            FontData::from_static(include_bytes!("../../../assets/fonts/Inter-Regular.ttf"));
        let face = raster.face(&data).unwrap();
        data.index = 99;
        assert!(raster.face(&data).is_none());
        assert!(raster
            .glyph(&face, '\u{10ffff}', 16., Color32::BLACK)
            .is_none());
        let glyph = raster.glyph(&face, 'Ж', 16., Color32::BLACK).unwrap();
        assert!(glyph.top < 0 && glyph.left < 8);
        assert_eq!(glyph.width * glyph.height, glyph.rgb.len());
        assert!(glyph.rgb.iter().any(|[r, g, b]| r != g || g != b));
        assert!(
            raster
                .glyph(&face, 'Ж', 32., Color32::WHITE)
                .unwrap()
                .height
                > glyph.height
        );
    }

    #[test]
    fn honors_display_order_strength_and_foreground() {
        let mask = [[0, 0, 0], [255, 255, 255], [10, 100, 200]];
        let mut bgr = mask;
        correct(&mut bgr, Color32::BLACK, true, 1., 0., 1.);
        assert_eq!(bgr[2], [200, 100, 10]);
        correct(&mut bgr, Color32::BLACK, false, 1., 0., 0.5);
        assert_eq!(bgr[2], [150, 100, 55]);
        let mut dark = mask;
        correct(&mut dark, Color32::BLACK, false, 1.8, 0.5, 1.);
        let mut light = mask;
        correct(&mut light, Color32::WHITE, false, 1.8, 0.5, 1.);
        assert_eq!(&dark[..2], &mask[..2]);
        assert_eq!(&light[..2], &mask[..2]);
        assert_ne!(dark[2], light[2]);
    }
}
