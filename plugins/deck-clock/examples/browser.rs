#[cfg(target_arch = "wasm32")]
#[path = "../../../src/extensions/deck_widgets.rs"]
mod extensions;
#[cfg(target_arch = "wasm32")]
#[path = "../../../src/ui/deck_widgets/surface.rs"]
mod surface;

#[cfg(target_arch = "wasm32")]
fn main() {
    dioxus::launch(harness::Bench);
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("Use dx serve --package deck-widget-bench --web");
}

#[cfg(target_arch = "wasm32")]
mod harness {
    use super::{
        extensions::*,
        surface::{prepare_clock, text_row, use_surface, WidgetSample},
    };
    use chrono::{
        format::{Item, Numeric, Pad},
        DateTime, FixedOffset, Local,
    };
    use dioxus::prelude::*;
    use std::{hint::black_box, rc::Rc};

    const MODULE: &[u8] = include_bytes!("../clock.json");
    const RUNS: usize = 2_000;
    const DATE: [Item<'static>; 5] = [
        Item::Numeric(Numeric::Year, Pad::Zero),
        Item::Literal("-"),
        Item::Numeric(Numeric::Month, Pad::Zero),
        Item::Literal("-"),
        Item::Numeric(Numeric::Day, Pad::Zero),
    ];
    const TIME: [Item<'static>; 5] = [
        Item::Numeric(Numeric::Hour, Pad::Zero),
        Item::Literal(":"),
        Item::Numeric(Numeric::Minute, Pad::Zero),
        Item::Literal(":"),
        Item::Numeric(Numeric::Second, Pad::Zero),
    ];

    #[derive(Clone, Copy)]
    enum Case {
        Off,
        Package,
        Native,
    }

    #[component]
    pub(super) fn Bench() -> Element {
        let mut case = use_signal(|| Case::Off);
        let mut timings = use_signal(String::new);
        let (pack_key, pack) = use_hook(|| {
            let manifest: serde_json::Value =
                serde_json::from_slice(include_bytes!("../manifest.json")).unwrap();
            let widget = &manifest["webapp"]["widgets"][0];
            let id = format!(
                "{}/{}",
                manifest["id"].as_str().unwrap(),
                widget["id"].as_str().unwrap()
            );
            let widget = DeckWidget {
                id,
                label: widget["label"].as_str().unwrap().into(),
                digest: "bundled".into(),
                module: serde_json::from_slice(MODULE).unwrap(),
            };
            (
                format!("{}@{}", widget.id, widget.digest),
                Rc::new(widget.module),
            )
        });
        let native = use_hook(|| Rc::new(native_template()));
        rsx! {
            document::Style { {include_str!("../../../assets/app.css")} }
            main { style: "margin:2rem;max-width:30rem",
                h1 { "Deck clock: package vs. direct Rust" }
                button { onclick: move |_| case.set(Case::Package), "Mount package" }
                button { onclick: move |_| case.set(Case::Native), "Mount native" }
                button { onclick: move |_| case.set(Case::Off), "Unmount" }
                button { onclick: move |_| timings.set(measure()), "Measure 2,000 evaluations" }
                div { style: "height:8rem;overflow:auto;margin-top:1rem;border:1px solid",
                    match case() {
                        Case::Off => rsx! {},
                        Case::Package => rsx! { PackageClock { key: "{pack_key}", module: pack } },
                        Case::Native => rsx! { NativeClock { module: native } },
                    }
                    div { style: "height:12rem;pointer-events:none", aria_hidden: "true" }
                }
                pre { {timings()} }
            }
        }
    }

    #[component]
    fn PackageClock(module: Rc<WidgetModule>) -> Element {
        use_surface(module, prepare_clock, render_clock)
    }

    #[component]
    fn NativeClock(module: Rc<WidgetModule>) -> Element {
        use_surface(module, |_| Some((1_000, sample_native)), render_clock)
    }

    fn render_clock(module: &WidgetModule, sample: &WidgetSample) -> Element {
        rsx! {
            for (index, row) in module.rows.iter().enumerate() {
                {text_row(row.style, sample.times.get(index).map_or("", String::as_str))}
            }
        }
    }

    fn native_template() -> WidgetModule {
        let row = |style, format: &str| WidgetRow {
            style,
            value: WidgetValue::LocalTime {
                format: format.into(),
            },
        };
        WidgetModule {
            protocol: WidgetProtocol::V1,
            refresh: WidgetRefresh::Second,
            rows: vec![
                row(WidgetStyle::Secondary, "%Y-%m-%d"),
                row(WidgetStyle::Primary, "%H:%M:%S"),
            ],
        }
    }

    fn sample_native(now: DateTime<FixedOffset>) -> WidgetSample {
        WidgetSample {
            times: vec![
                now.format_with_items(DATE.iter()).to_string(),
                now.format_with_items(TIME.iter()).to_string(),
            ],
            date: None,
        }
    }

    fn measure() -> String {
        let performance = web_sys::window().unwrap().performance().unwrap();
        let now = Local::now().fixed_offset();
        let module: WidgetModule = serde_json::from_slice(MODULE).unwrap();
        let (_, pack_sample) = prepare_clock(&module).unwrap();
        assert_eq!(pack_sample(now), sample_native(now));

        let batch = |operation: &mut dyn FnMut(usize)| {
            let started = performance.now();
            for tick in 0..RUNS {
                operation(tick);
            }
            performance.now() - started
        };
        let decode = batch(&mut |_| {
            let _: WidgetModule = black_box(serde_json::from_slice(black_box(MODULE)).unwrap());
        });
        let prepare = batch(&mut |_| {
            let _ = black_box(prepare_clock(black_box(&module)));
        });
        let packaged = batch(&mut |tick| {
            black_box(pack_sample(black_box(
                now + chrono::TimeDelta::seconds(tick as i64),
            )));
        });
        let native = batch(&mut |tick| {
            black_box(sample_native(black_box(
                now + chrono::TimeDelta::seconds(tick as i64),
            )));
        });
        format!("{RUNS} iterations (ms)\nJSON decode: {decode:.2}\nPackage preparation: {prepare:.2}\nPackage sample: {packaged:.2}\nDirect Rust sample: {native:.2}\nDirect preparation: compile-time format items")
    }
}
