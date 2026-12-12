//! Translate CLI times and frame indices to absolute timeline positions.

use std::{ops::Range, path::Path};

use clap::Args;

use crate::CliError;

#[derive(Args, Default, serde::Serialize)]
pub(super) struct Selection {
    /// Save a single zero-based frame as a PNG.
    #[arg(long, conflicts_with_all = ["from", "to"])]
    frame: Option<u32>,
    /// First frame to encode (inclusive, default 0).
    #[arg(long)]
    from: Option<u32>,
    /// Stop before this frame (exclusive, default end of film).
    #[arg(long)]
    to: Option<u32>,
}

pub(super) enum Export<'a> {
    Still { index: u32, path: &'a Path },
    Film(Range<u32>),
}

impl Selection {
    pub(super) const fn has_bounds(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }

    pub(super) fn resolve<'a>(
        &self,
        total: u32,
        path: Option<&'a Path>,
    ) -> Result<Export<'a>, CliError> {
        if let Some(frame) = self.frame {
            let path = path
                .filter(|p| {
                    p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                })
                .ok_or_else(|| CliError::Usage("--frame requires --out <frame.png>".into()))?;
            if frame >= total {
                return Err(CliError::Usage(format!("frame {frame} outside 0..{total}")));
            }
            return Ok(Export::Still { index: frame, path });
        }
        let from = self.from.unwrap_or(0);
        let to = self.to.unwrap_or(total);
        if from >= to || to > total {
            return Err(CliError::Usage(format!(
                "invalid range {from}..{to}, expected 0 <= from < to <= {total}"
            )));
        }
        Ok(Export::Film(from..to))
    }
}

impl Export<'_> {
    pub(super) fn range(&self) -> Range<u32> {
        match self {
            Self::Still { index, .. } => *index..*index + 1,
            Self::Film(range) => range.clone(),
        }
    }
}
