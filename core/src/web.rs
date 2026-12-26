//! Files of the web UI. Release builds contain them. Debug builds read them
//! from `web/dist` or the folder in `DENLAB_WEB_DIR`, so that they do not have
//! to be built again after a change of the web UI.
//!
//! @relation(ARCH-003, scope=file)

use std::borrow::Cow;

#[cfg(not(debug_assertions))]
pub fn file(name: &str) -> Option<Cow<'static, [u8]>> {
    static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/web.rs"));
    let (_, content) = FILES.iter().find(|(file, _)| *file == name)?;
    Some(Cow::Borrowed(content))
}

#[cfg(debug_assertions)]
pub fn file(name: &str) -> Option<Cow<'static, [u8]>> {
    use std::path::{Component, Path, PathBuf};
    // Nothing outside of the folder.
    let inside = |part| matches!(part, Component::Normal(_));
    if !Path::new(name).components().all(inside) {
        return None;
    }
    let folder = std::env::var_os("DENLAB_WEB_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist"),
        PathBuf::from,
    );
    std::fs::read(folder.join(name)).ok().map(Cow::Owned)
}

pub fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, ending)| ending) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}
