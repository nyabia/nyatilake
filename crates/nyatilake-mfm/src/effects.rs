//! Effect declarations are generated from a small allowlist, never from raw CSS.

macro_rules! function_catalog {
    ($($kind:ident => $name:literal $(+ $args:literal)?),+ $(,)?) => {
        #[derive(Clone, Copy)]
        enum Function {
            $($kind),+
        }

        impl Function {
            fn from_name(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$kind),)+
                    _ => None,
                }
            }
        }

        /// Suggested MFM headers, including starter values for mandatory arguments.
        pub const FUNCTION_HEADERS: &[&str] = &[$(concat!($name $(, $args)?)),+];
    };
}

function_catalog! {
    Tada => "tada",
    Jelly => "jelly",
    Twitch => "twitch",
    Shake => "shake",
    Spin => "spin",
    Jump => "jump",
    Bounce => "bounce",
    Rainbow => "rainbow",
    Sparkle => "sparkle",
    X2 => "x2",
    X3 => "x3",
    X4 => "x4",
    Flip => "flip",
    Rotate => "rotate",
    Scale => "scale",
    Position => "position",
    Fg => "fg" + ".color=000",
    Bg => "bg" + ".color=fff",
    Border => "border",
    Font => "font" + ".serif",
    Blur => "blur",
}

#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    name: String,
    class: &'static str,
    style: String,
}

impl Effect {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn class(&self) -> &'static str {
        self.class
    }
    pub fn style(&self) -> &str {
        &self.style
    }
    pub fn is_animated(&self) -> bool {
        matches!(
            self.name.as_str(),
            "tada"
                | "jelly"
                | "twitch"
                | "shake"
                | "spin"
                | "jump"
                | "bounce"
                | "rainbow"
                | "sparkle"
        )
    }
}

pub(crate) fn parse_effect(header: &str) -> Option<Effect> {
    if header.len() > 256 {
        return None;
    }
    let (name, args) = header.split_once('.').unwrap_or((header, ""));
    let function = Function::from_name(name)?;
    let mut args: Vec<(&str, Option<&str>)> = if args.is_empty() {
        Vec::new()
    } else {
        args.split(',')
            .map(|arg| {
                let (name, value) = arg
                    .split_once('=')
                    .map_or((arg, None), |(k, v)| (k, Some(v)));
                (name, value)
            })
            .collect()
    };

    if args.len() > 8 {
        return None;
    }
    // Duplicates are ambiguous and must not silently change meaning.
    if args
        .iter()
        .enumerate()
        .any(|(i, arg)| args[..i].iter().any(|old| old.0 == arg.0))
    {
        return None;
    }

    let mut style = String::new();
    use Function::*;
    let class = match function {
        Tada | Jelly | Twitch | Shake | Spin | Jump | Bounce | Rainbow => {
            let (class, default_speed) = match function {
                Tada => ("mfm-effect mfm-tada", "1s"),
                Jelly => ("mfm-effect mfm-jelly", "1s"),
                Twitch => ("mfm-effect mfm-twitch", "0.5s"),
                Shake => ("mfm-effect mfm-shake", "0.5s"),
                Jump => ("mfm-effect mfm-jump", "0.75s"),
                Bounce => ("mfm-effect mfm-bounce", "0.75s"),
                Spin => {
                    let left = take_flag(&mut args, "left")?;
                    let alternate = take_flag(&mut args, "alternate")?;
                    let x = take_flag(&mut args, "x")?;
                    let y = take_flag(&mut args, "y")?;
                    let direction = if left {
                        "reverse"
                    } else if alternate {
                        "alternate"
                    } else {
                        "normal"
                    };
                    style.push_str(&format!("animation-direction:{direction};"));

                    let class = if x {
                        "mfm-effect mfm-spin-x"
                    } else if y {
                        "mfm-effect mfm-spin-y"
                    } else {
                        "mfm-effect mfm-spin"
                    };
                    (class, "1.5s")
                }
                _ => ("mfm-effect mfm-rainbow", "1s"),
            };
            let speed = take_seconds(&mut args, "speed", default_speed)?;
            let delay = take_seconds(&mut args, "delay", "0s")?;
            style.push_str(&format!("--mfm-speed:{speed};--mfm-delay:{delay};"));
            class
        }

        X2 => "mfm-size mfm-x2",
        X3 => "mfm-size mfm-x3",
        X4 => "mfm-size mfm-x4",

        Flip => {
            let horizontal = take_flag(&mut args, "h")?;
            let vertical = take_flag(&mut args, "v")?;
            style = format!(
                "transform:scale({},{});",
                if horizontal || !vertical { -1 } else { 1 },
                if vertical { -1 } else { 1 }
            );
            "mfm-effect mfm-geometry"
        }

        Rotate => {
            let degrees = take_number(&mut args, "deg", 90.0)?;
            style = format!("transform:rotate({degrees}deg);");
            "mfm-effect mfm-geometry"
        }

        Scale => {
            let x = take_number(&mut args, "x", 1.0)?;
            let y = take_number(&mut args, "y", 1.0)?;
            style = format!("transform:scale({x},{y});");
            "mfm-effect mfm-geometry"
        }

        Position => {
            let x = take_number(&mut args, "x", 0.0)?;
            let y = take_number(&mut args, "y", 0.0)?;
            style = format!("transform:translate({x}em,{y}em);");
            "mfm-effect mfm-geometry"
        }

        Fg | Bg => {
            let color = take_value(&mut args, "color")??;
            if !matches!(color.len(), 3 | 4 | 6) || !color.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let property = if matches!(function, Fg) {
                "color"
            } else {
                "background-color"
            };
            style = format!("{property}:#{color};");
            "mfm-effect"
        }

        Border => {
            let width = take_number(&mut args, "width", 1.0)?;
            let radius = take_number(&mut args, "radius", 0.0)?;
            if width < 0.0 || radius < 0.0 {
                return None;
            }
            let border_style = match take_value(&mut args, "style") {
                None => "solid",
                Some(Some(value))
                    if matches!(
                        value,
                        "hidden"
                            | "dotted"
                            | "dashed"
                            | "solid"
                            | "double"
                            | "groove"
                            | "ridge"
                            | "inset"
                            | "outset"
                    ) =>
                {
                    value
                }
                _ => return None,
            };
            let (prefix, color) = match take_value(&mut args, "color") {
                None => ("", "var(--accent,#0f766e)"),
                Some(Some(value))
                    if matches!(value.len(), 3 | 4 | 6)
                        && value.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                {
                    ("#", value)
                }
                _ => return None,
            };
            let noclip = take_flag(&mut args, "noclip")?;
            style = format!(
                "border:{width}px {border_style} {prefix}{color};border-radius:{radius}px;"
            );
            if !noclip {
                style.push_str("overflow:clip;");
            }
            "mfm-effect"
        }

        Font => {
            if args.len() != 1 || args[0].1.is_some() {
                return None;
            }
            let font = match args.remove(0).0 {
                "serif" => "serif",
                "monospace" => "monospace",
                "cursive" => "cursive",
                "fantasy" => "fantasy",
                "sans-serif" => "sans-serif",
                _ => return None,
            };
            style = format!("font-family:{font};");
            "mfm-effect"
        }

        Sparkle => "mfm-sparkle",

        Blur => "mfm-effect mfm-blur",
    };

    if !args.is_empty() {
        return None;
    }
    Some(Effect {
        name: name.into(),
        class,
        style,
    })
}

fn take_value<'a>(
    args: &mut Vec<(&'a str, Option<&'a str>)>,
    name: &str,
) -> Option<Option<&'a str>> {
    let index = args.iter().position(|(key, _)| *key == name)?;
    Some(args.remove(index).1)
}

fn take_flag<'a>(args: &mut Vec<(&'a str, Option<&'a str>)>, name: &str) -> Option<bool> {
    match take_value(args, name) {
        None => Some(false),
        Some(None) => Some(true),
        Some(Some(_)) => None,
    }
}

fn take_seconds<'a>(
    args: &mut Vec<(&'a str, Option<&'a str>)>,
    name: &str,
    default: &'static str,
) -> Option<&'a str> {
    let Some(value) = take_value(args, name) else {
        return Some(default);
    };
    let value = value?;
    let number = value.strip_suffix('s')?;
    let magnitude = number.strip_prefix('-').unwrap_or(number);
    if magnitude.ends_with('.')
        || !magnitude
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        || !number.parse::<f64>().ok()?.is_finite()
    {
        return None;
    }
    Some(value)
}

fn take_number<'a>(
    args: &mut Vec<(&'a str, Option<&'a str>)>,
    name: &str,
    default: f64,
) -> Option<f64> {
    let Some(value) = take_value(args, name) else {
        return Some(default);
    };
    let number: f64 = value?.parse().ok()?;
    number.is_finite().then_some(number)
}

/// Shared stylesheet for the Dioxus adapter. The containing note clips effects
/// instead of covering controls.
pub const STYLES: &str = include_str!("styles.css");
