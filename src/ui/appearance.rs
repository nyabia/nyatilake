use crate::models::preferences::{Appearance, ColorTheme, FontSize};

pub fn theme_value(theme: ColorTheme) -> &'static str {
    match theme {
        ColorTheme::Light => "light",
        ColorTheme::Dark => "dark",
    }
}

pub fn font_size_value(font_size: FontSize) -> &'static str {
    match font_size {
        FontSize::VerySmall => "very_small",
        FontSize::Small => "small",
        FontSize::Normal => "normal",
        FontSize::Large => "large",
        FontSize::VeryLarge => "very_large",
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub fn accent_contrast(accent: &str) -> &'static str {
    let bytes = accent.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !accent.is_ascii() {
        return "#ffffff";
    }
    let channel = |index: usize| {
        u8::from_str_radix(&accent[index..index + 2], 16).unwrap_or(0) as f64 / 255.0
    };
    let linear = |value: f64| {
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(channel(1))
        + 0.7152 * linear(channel(3))
        + 0.0722 * linear(channel(5));
    if luminance > 0.4 {
        "#0b1412"
    } else {
        "#ffffff"
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub fn apply_document_appearance(appearance: &Appearance) {
    let Some(root) = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
    else {
        return;
    };
    let _ = root.set_attribute("data-theme", theme_value(appearance.theme));
    let _ = root.set_attribute("data-font-size", font_size_value(appearance.font_size));
    if let Some(accent) = appearance.accent_color.as_deref() {
        let style = format!(
            "--accent:{accent};--accent-contrast:{}",
            accent_contrast(accent)
        );
        let _ = root.set_attribute("style", &style);
    } else {
        let _ = root.remove_attribute("style");
    }
}

#[cfg(not(all(feature = "web", target_arch = "wasm32")))]
pub fn apply_document_appearance(_appearance: &Appearance) {}

/// Applies the SSR account preference before the stylesheets paint. The
/// hydration effect keeps it current after account changes.
pub const APPEARANCE_SCRIPT: &str = r#"(function () {
  var root = document.documentElement;
  function contrast(hex) {
    if (!/^#[0-9a-fA-F]{6}$/.test(hex)) return '#ffffff';
    function linear(value) {
      return value <= 0.03928 ? value / 12.92 : Math.pow((value + 0.055) / 1.055, 2.4);
    }
    var r = linear(parseInt(hex.slice(1, 3), 16) / 255);
    var g = linear(parseInt(hex.slice(3, 5), 16) / 255);
    var b = linear(parseInt(hex.slice(5, 7), 16) / 255);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.4 ? '#0b1412' : '#ffffff';
  }
  var theme = document.querySelector('meta[name="nyatilake-appearance-theme"]');
  var size = document.querySelector('meta[name="nyatilake-appearance-font-size"]');
  var accent = document.querySelector('meta[name="nyatilake-appearance-accent"]');
  if (theme && theme.content) root.setAttribute('data-theme', theme.content);
  if (size && size.content) root.setAttribute('data-font-size', size.content);
  if (accent && accent.content) {
    root.style.setProperty('--accent', accent.content);
    root.style.setProperty('--accent-contrast', contrast(accent.content));
  }
})();"#;
