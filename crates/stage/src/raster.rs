//! Turns image and SVG files into RGBA pixels, with one font database shared by every SVG.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use image::RgbaImage;
use resvg::{tiny_skia, usvg};

use crate::StageError;

pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) struct Raster {
    fontdb: OnceLock<Arc<usvg::fontdb::Database>>,
}

fn shared_system_fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    Arc::clone(FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    }))
}

impl Raster {
    /// System fonts plus `fonts` (TTF or OTF files), resolved against `base`.
    pub(crate) fn new(base: &Path, fonts: &[PathBuf]) -> Result<Self, StageError> {
        if fonts.is_empty() {
            return Ok(Self {
                fontdb: OnceLock::new(),
            });
        }
        // Explicit font files must exist even if no text uses them.
        let mut db = (*shared_system_fonts()).clone();
        for font in fonts {
            let path = base.join(font);
            db.load_font_file(&path).map_err(|e| StageError::Texture {
                path: path.clone(),
                source: Box::new(e),
            })?;
        }
        Ok(Self {
            fontdb: OnceLock::from(Arc::new(db)),
        })
    }

    /// A PNG or JPEG as is, or an SVG at `scale` times its own size.
    pub(crate) fn file(&self, path: &Path, scale: f32) -> Result<RgbaImage, BoxError> {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        {
            let svg = std::fs::read_to_string(path)?;
            let tree = self.parse(&svg, path.parent())?;
            let size = tree.size();
            Self::render(
                &tree,
                (size.width() * scale).round() as u32,
                (size.height() * scale).round() as u32,
            )
        } else {
            Ok(image::open(path)?.into_rgba8())
        }
    }

    /// An SVG document drawn into exactly `width` x `height` pixels.
    pub(crate) fn svg(
        &self,
        svg: &str,
        resources: Option<&Path>,
        width: u32,
        height: u32,
    ) -> Result<RgbaImage, BoxError> {
        let tree = self.parse(svg, resources)?;
        Self::render(&tree, width, height)
    }

    fn parse(&self, svg: &str, resources: Option<&Path>) -> Result<usvg::Tree, BoxError> {
        let mut options = usvg::Options::default();
        // Only generated paths and shapes omit resources. Text and external SVGs need fonts.
        if let Some(dir) = resources {
            options.resources_dir = Some(dir.to_path_buf());
            options.fontdb = Arc::clone(self.fontdb.get_or_init(shared_system_fonts));
        }
        Ok(usvg::Tree::from_str(svg, &options)?)
    }

    fn render(tree: &usvg::Tree, width: u32, height: u32) -> Result<RgbaImage, BoxError> {
        let (width, height) = (width.max(1), height.max(1));
        let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("image too large")?;
        let size = tree.size();
        let transform = tiny_skia::Transform::from_scale(
            width as f32 / size.width(),
            height as f32 / size.height(),
        );
        resvg::render(tree, transform, &mut pixmap.as_mut());
        // tiny-skia stores premultiplied alpha; images are straight alpha.
        let mut rgba = pixmap.take();
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3];
            if a > 0 && a < 255 {
                for c in &mut px[..3] {
                    *c = ((u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                }
            }
        }
        RgbaImage::from_raw(width, height, rgba).ok_or_else(|| "pixmap size mismatch".into())
    }
}

/// The smallest box holding every pixel that is more than faintly visible, in pixels.
pub(crate) fn ink_box(img: &RgbaImage) -> Option<[u32; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, px) in img.enumerate_pixels() {
        if px[3] > 24 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x0 < x1).then_some([x0, y0, x1, y1])
}
