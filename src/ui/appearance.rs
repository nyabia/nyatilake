mod background;
pub(super) use background::BackgroundSettings;

use crate::models::preferences::{Appearance, ColorTheme, FontSize};
use std::fmt::Write;

pub(super) fn default_accent(theme: ColorTheme) -> &'static str {
    match theme {
        ColorTheme::Light => "#24786b",
        ColorTheme::Dark => "#5cc7b1",
    }
}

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

#[derive(Clone, Copy)]
struct Color([u8; 3]);

impl Color {
    fn parse(value: &str) -> Option<Self> {
        let hex = value.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        Some(Self([rgb[1], rgb[2], rgb[3]]))
    }

    const fn gray(value: u8) -> Self {
        Self([value; 3])
    }

    fn mix(self, target: Self, percent: u8) -> Self {
        let percent = u16::from(percent);
        Self(std::array::from_fn(|i| {
            ((u16::from(self.0[i]) * (100 - percent) + u16::from(target.0[i]) * percent + 50) / 100)
                as u8
        }))
    }

    fn luminance(self) -> f64 {
        let [r, g, b] = self.0.map(|byte| {
            let value = f64::from(byte) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn readable(self, text: Self, backgrounds: &[f64], minimum: f64) -> Self {
        // The palette's backgrounds are all on the opposite side of the sRGB
        // scale. Search for the smallest adjustment towards the text pole.
        let (mut low, mut high) = (0, 100);
        while low < high {
            let middle = (low + high) / 2;
            let luminance = self.mix(text, middle).luminance();
            if backgrounds
                .iter()
                .all(|&backdrop| contrast(luminance, backdrop) >= minimum)
            {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        self.mix(text, low)
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

fn contrast(a: f64, b: f64) -> f64 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const PALETTE_TOKENS: [&str; 21] = [
    "--bg",
    "--surface",
    "--surface-alt",
    "--surface-sunken",
    "--field-bg",
    "--hover-bg",
    "--hover-border",
    "--border",
    "--field-border",
    "--selection-bg",
    "--teal-soft",
    "--ink",
    "--muted",
    "--field-placeholder",
    "--accent",
    "--accent-contrast",
    "--teal-dark",
    "--focus-ring",
    "--tooltip-bg",
    "--tooltip-ink",
    "--mention-domain",
];

fn palette(appearance: &Appearance) -> Option<[Color; PALETTE_TOKENS.len()]> {
    let seed = Color::parse(appearance.accent_color.as_deref()?)?;
    let dark = appearance.theme == ColorTheme::Dark;
    let tint = |light, dark_value, amount| {
        Color::gray(if dark { dark_value } else { light }).mix(seed, amount)
    };
    let (paper, text) = if dark {
        (Color::gray(0), Color::gray(255))
    } else {
        (Color::gray(255), Color::gray(0))
    };
    let bg = tint(247, 17, 8);
    let surface = tint(255, 24, 5);
    let alt = tint(251, 29, 8);
    let sunken = tint(242, 20, 8);
    let field = tint(255, 19, 3);
    let hover = tint(248, 34, 12);
    let active = tint(237, 45, 15);
    let selection = tint(225, 58, 20);
    // Account for the translucent timeline surface with either extreme behind it.
    let backdrops = [
        bg,
        surface,
        alt,
        sunken,
        field,
        hover,
        active,
        selection,
        surface.mix(text, 5),
    ]
    .map(Color::luminance);
    let accent = seed.readable(text, &backdrops, 4.5);
    let emphasis = accent.mix(text, 20);
    let ink = tint(24, 239, 12).readable(text, &backdrops, 4.5);
    let muted = tint(79, 175, 17).readable(text, &backdrops, 4.5);
    let placeholder = tint(91, 162, 17).readable(text, &backdrops, 4.5);
    let focus = seed.readable(text, &backdrops, 3.0);
    let field_border = tint(163, 107, 22).readable(text, &backdrops, 3.0);
    Some([
        bg,
        surface,
        alt,
        sunken,
        field,
        hover,
        field_border.mix(text, 8),
        tint(218, 62, 24),
        field_border,
        selection,
        active,
        ink,
        muted,
        placeholder,
        accent,
        paper,
        emphasis,
        focus,
        ink,
        surface,
        emphasis,
    ])
}

pub(super) fn palette_style(appearance: &Appearance) -> Option<String> {
    let colors = palette(appearance)?;
    let mut style = String::new();
    for (name, color) in PALETTE_TOKENS.into_iter().zip(colors) {
        let _ = write!(style, "{name}:{color};");
    }
    Some(style)
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
fn document_root() -> Option<web_sys::HtmlElement> {
    use web_sys::wasm_bindgen::JsCast;

    web_sys::window()?
        .document()?
        .document_element()?
        .dyn_into()
        .ok()
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) fn apply_document_appearance(appearance: &Appearance) {
    let Some(root) = document_root() else { return };
    let _ = root.set_attribute("data-theme", theme_value(appearance.theme));
    let _ = root.set_attribute("data-font-size", font_size_value(appearance.font_size));
    let style = root.style();
    if let Some(colors) = palette(appearance) {
        for (name, color) in PALETTE_TOKENS.into_iter().zip(colors) {
            let _ = style.set_property(name, &color.to_string());
        }
    } else {
        for name in PALETTE_TOKENS {
            let _ = style.remove_property(name);
        }
    }
    if let Some(meta) = root.owner_document().and_then(|doc| {
        doc.query_selector("meta[name='theme-color']")
            .ok()
            .flatten()
    }) {
        let chrome = style.get_property_value("--bg").unwrap_or_default();
        let _ = meta.set_attribute(
            "content",
            if chrome.is_empty() {
                "#26796b"
            } else {
                &chrome
            },
        );
    }
}

#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub(super) use background::apply_account_background;

/// Installs the same generated palette used after hydration, before first paint.
pub const APPEARANCE_SCRIPT: &str = r#"(function () {
  var root = document.documentElement;
  var theme = document.querySelector('meta[name="nyatilake-appearance-theme"]');
  var size = document.querySelector('meta[name="nyatilake-appearance-font-size"]');
  var palette = document.querySelector('meta[name="nyatilake-appearance-palette"]');
  if (theme && theme.content) root.setAttribute('data-theme', theme.content);
  if (size && size.content) root.setAttribute('data-font-size', size.content);
  if (palette) {
    palette.content.split(';').forEach(function (token) {
      var split = token.indexOf(':');
      if (split > 0) root.style.setProperty(token.slice(0, split), token.slice(split + 1));
    });
    var chrome = document.querySelector('meta[name="theme-color"]');
    if (chrome) chrome.content = root.style.getPropertyValue('--bg');
  }
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_palette_keeps_readable_contrast_for_extreme_and_saturated_seeds() {
        for theme in [ColorTheme::Light, ColorTheme::Dark] {
            for seed in [
                "#FFFFFF", "#000000", "#ffff00", "#00ff00", "#ff0000", "#0000ff", "#777777",
            ] {
                let colors = palette(&Appearance {
                    theme,
                    accent_color: Some(seed.into()),
                    ..Appearance::default()
                })
                .unwrap();
                let token = |name: &str| {
                    colors[PALETTE_TOKENS
                        .iter()
                        .position(|&token| token == name)
                        .unwrap()]
                };
                let extreme = Color::gray(if theme == ColorTheme::Light { 0 } else { 255 });
                let paper_over_image = token("--surface").mix(extreme, 5);
                let backgrounds = [
                    token("--bg"),
                    token("--surface"),
                    token("--surface-alt"),
                    token("--surface-sunken"),
                    token("--field-bg"),
                    token("--hover-bg"),
                    token("--teal-soft"),
                    token("--selection-bg"),
                    paper_over_image,
                ];
                let check = |fg: &str, bg: Color, minimum| {
                    assert!(
                        contrast(token(fg).luminance(), bg.luminance()) >= minimum,
                        "{theme:?} {seed} {fg} on {bg}"
                    );
                };
                for bg in backgrounds {
                    for fg in [
                        "--ink",
                        "--muted",
                        "--field-placeholder",
                        "--accent",
                        "--teal-dark",
                    ] {
                        check(fg, bg, 4.5);
                    }
                    for indicator in ["--focus-ring", "--field-border", "--hover-border"] {
                        check(indicator, bg, 3.0);
                    }
                }
                for bg in ["--accent", "--teal-dark"] {
                    check("--accent-contrast", token(bg), 4.5);
                }
            }
        }
    }

    #[test]
    fn selected_hue_tints_chrome_and_content_surfaces() {
        for theme in [ColorTheme::Light, ColorTheme::Dark] {
            for (seed, channel, other) in [("#ff0000", 0, 2), ("#0000ff", 2, 0)] {
                let colors = palette(&Appearance {
                    theme,
                    accent_color: Some(seed.into()),
                    ..Appearance::default()
                })
                .unwrap();
                for (token, color) in PALETTE_TOKENS.into_iter().zip(colors) {
                    if [
                        "--bg",
                        "--surface",
                        "--surface-alt",
                        "--hover-bg",
                        "--teal-soft",
                        "--border",
                        "--muted",
                    ]
                    .contains(&token)
                    {
                        assert!(
                            color.0[channel] > color.0[other],
                            "{theme:?} {seed} {token}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn unset_and_non_hex_accents_leave_builtin_palette_untouched() {
        assert!(palette_style(&Appearance::default()).is_none());
        for invalid in ["#", "blue", "#+a0000", "#😀xx", "#001122;"] {
            assert!(palette_style(&Appearance {
                accent_color: Some(invalid.into()),
                ..Appearance::default()
            })
            .is_none());
        }
    }
}
