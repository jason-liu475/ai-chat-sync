//! Load one available system CJK font so Chinese and English render cleanly
//! without bundling megabytes of font data into the executable.
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::{fs, path::Path, sync::Arc};

const CANDIDATES: &[&str] = &[
    #[cfg(windows)]
    r"C:\Windows\Fonts\msyh.ttc",
    #[cfg(windows)]
    r"C:\Windows\Fonts\msyh.ttf",
    #[cfg(windows)]
    r"C:\Windows\Fonts\simhei.ttf",
    #[cfg(windows)]
    r"C:\Windows\Fonts\Deng.ttf",
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/PingFang.ttc",
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/STHeiti Light.ttc",
    #[cfg(target_os = "macos")]
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    #[cfg(all(unix, not(target_os = "macos")))]
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    #[cfg(all(unix, not(target_os = "macos")))]
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    #[cfg(all(unix, not(target_os = "macos")))]
    "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    #[cfg(all(unix, not(target_os = "macos")))]
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    #[cfg(all(unix, not(target_os = "macos")))]
    "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
];

pub(super) fn install(ctx: &egui::Context) {
    let Some(bytes) = CANDIDATES
        .iter()
        .map(Path::new)
        .filter(|p| p.is_file())
        .find_map(|p| fs::read(p).ok())
    else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "system-cjk".to_owned(),
        Arc::new(FontData::from_owned(bytes)),
    );
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        list.push("system-cjk".to_owned());
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        list.push("system-cjk".to_owned());
    }
    ctx.set_fonts(fonts);
}
