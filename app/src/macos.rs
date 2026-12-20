use crate::{backend::Result, commands::Desktop, types::AppError};
use std::path::Path;

pub struct NativeDesktop;

fn unavailable() -> AppError {
    AppError {
        kind: "app".into(),
        message: "Clipboard and Finder are not available yet.".into(),
    }
}

impl Desktop for NativeDesktop {
    fn copy_text(&self, _text: &str) -> Result<()> {
        Err(unavailable())
    }

    fn reveal(&self, _path: &Path) -> Result<()> {
        Err(unavailable())
    }

    fn open(&self, _path: &Path) -> Result<()> {
        Err(unavailable())
    }
}
