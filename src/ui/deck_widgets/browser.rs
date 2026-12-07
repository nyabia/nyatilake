use super::WidgetSample;
use chrono::{DateTime, FixedOffset, Local};
use dioxus::prelude::*;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
};
use web_sys::{
    js_sys::Array,
    wasm_bindgen::{closure::Closure, JsCast},
    Document, Element, IntersectionObserver, IntersectionObserverEntry, Window,
};

pub(super) struct Clock {
    ticker: Rc<Ticker>,
    observer: IntersectionObserver,
    _intersect: Closure<dyn FnMut(Array)>,
    on_visibility: Closure<dyn FnMut()>,
}

struct Ticker {
    document: Document,
    window: Window,
    visible: Cell<bool>,
    timeout: Cell<Option<i32>>,
    period: i64,
    sample: Box<dyn Fn(DateTime<FixedOffset>) -> WidgetSample>,
    values: Signal<WidgetSample>,
    on_tick: Closure<dyn FnMut()>,
}

impl Clock {
    pub(super) fn mount(
        target: &Element,
        period: u32,
        sample: impl Fn(DateTime<FixedOffset>) -> WidgetSample + 'static,
        values: Signal<WidgetSample>,
    ) -> Option<Self> {
        let document = target.owner_document()?;
        let window = document.default_view()?;
        let ticker = Rc::new_cyclic(|weak: &Weak<Ticker>| {
            let weak = weak.clone();
            let on_tick = Closure::new(move || {
                if let Some(ticker) = weak.upgrade() {
                    ticker.timeout.set(None);
                    ticker.tick();
                }
            });
            Ticker {
                document,
                window,
                visible: Cell::new(false),
                timeout: Cell::new(None),
                period: period.into(),
                sample: Box::new(sample),
                values,
                on_tick,
            }
        });

        let weak = Rc::downgrade(&ticker);
        let intersect = Closure::<dyn FnMut(Array)>::new(move |entries: Array| {
            let Some(ticker) = weak.upgrade() else {
                return;
            };
            let Ok(entry) = entries
                .get(entries.length().saturating_sub(1))
                .dyn_into::<IntersectionObserverEntry>()
            else {
                return;
            };
            let visible = entry.is_intersecting();
            if ticker.visible.replace(visible) != visible {
                ticker.refresh();
            }
        });
        let observer = IntersectionObserver::new(intersect.as_ref().unchecked_ref()).ok()?;

        let weak = Rc::downgrade(&ticker);
        let on_visibility = Closure::<dyn FnMut()>::new(move || {
            if let Some(ticker) = weak.upgrade() {
                ticker.refresh();
            }
        });
        ticker
            .document
            .add_event_listener_with_callback(
                "visibilitychange",
                on_visibility.as_ref().unchecked_ref(),
            )
            .ok()?;
        observer.observe(target);
        Some(Self {
            ticker,
            observer,
            _intersect: intersect,
            on_visibility,
        })
    }
}

impl Ticker {
    fn stop(&self) {
        if let Some(id) = self.timeout.take() {
            self.window.clear_timeout_with_handle(id);
        }
    }

    fn refresh(&self) {
        self.stop();
        self.tick();
    }

    fn tick(&self) {
        if !self.visible.get() || self.document.hidden() {
            return;
        }
        let instant = Local::now().fixed_offset();
        let wait = self.period - instant.timestamp_millis().rem_euclid(self.period);
        let mut values = self.values;
        let sample = (self.sample)(instant);
        if *values.peek() != sample {
            values.set(sample);
        }

        self.timeout.set(
            self.window
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    self.on_tick.as_ref().unchecked_ref(),
                    wait as i32,
                )
                .ok(),
        );
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.ticker.stop();
        self.observer.disconnect();
        let _ = self.ticker.document.remove_event_listener_with_callback(
            "visibilitychange",
            self.on_visibility.as_ref().unchecked_ref(),
        );
    }
}
