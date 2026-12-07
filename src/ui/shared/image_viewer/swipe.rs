#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Close,
    Step(isize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
}

fn dominant_axis(dx: f64, dy: f64, distance: f64) -> Option<Axis> {
    let (x, y) = (dx.abs(), dy.abs());
    if y >= distance && y >= 1.35 * x {
        Some(Axis::Vertical)
    } else if x >= distance && x >= 1.35 * y {
        Some(Axis::Horizontal)
    } else {
        None
    }
}

struct Contact {
    id: i32,
    x: f64,
    y: f64,
    axis: Option<Axis>,
}

#[derive(Default)]
pub(super) struct Swipe {
    contact: Option<Contact>,
    pub(super) suppress_click: bool,
}

impl Swipe {
    pub(super) fn start(&mut self, id: i32, x: f64, y: f64) {
        *self = Self {
            contact: Some(Contact {
                id,
                x,
                y,
                axis: None,
            }),
            suppress_click: false,
        };
    }

    pub(super) fn track(&mut self, id: i32, x: f64, y: f64) {
        if let Some(contact) = self.contact.as_mut().filter(|contact| contact.id == id) {
            let (dx, dy) = (x - contact.x, y - contact.y);
            self.suppress_click |= dx.abs().max(dy.abs()) >= 10.0;
            contact.axis = contact.axis.or_else(|| dominant_axis(dx, dy, 16.0));
        }
    }

    pub(super) fn finish(&mut self, id: i32, x: f64, y: f64) -> Option<Action> {
        if self.contact.as_ref()?.id != id {
            return None;
        }
        self.track(id, x, y);
        let contact = self.contact.take()?;
        let (dx, dy) = (x - contact.x, y - contact.y);
        let axis = dominant_axis(dx, dy, 72.0)?;
        if contact.axis != Some(axis) {
            return None;
        }
        Some(match axis {
            Axis::Vertical => Action::Close,
            Axis::Horizontal => Action::Step(if dx < 0.0 { 1 } else { -1 }),
        })
    }

    pub(super) fn interrupt(&mut self) {
        self.suppress_click |= self.contact.take().is_some();
    }

    pub(super) fn cancel(&mut self, id: i32) {
        if self
            .contact
            .as_ref()
            .is_some_and(|contact| contact.id == id)
        {
            self.interrupt();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Swipe};

    #[test]
    fn vertical_and_gallery_swipes_require_a_dominant_completed_axis() {
        let mut swipe = Swipe::default();
        for (end_x, end_y, expected) in [
            (22.0, 96.0, Some(Action::Close)),
            (18.0, -95.0, Some(Action::Close)),
            (-92.0, 14.0, Some(Action::Step(1))),
            (92.0, 14.0, Some(Action::Step(-1))),
            (70.0, 82.0, None),
            (6.0, 60.0, None),
        ] {
            swipe.start(4, 0.0, 0.0);
            assert_eq!(swipe.finish(4, end_x, end_y), expected);
            assert!(swipe.suppress_click);
        }

        swipe.start(4, 0.0, 0.0);
        swipe.track(4, 50.0, 2.0);
        assert_eq!(swipe.finish(4, 15.0, 150.0), None);
        assert!(swipe.suppress_click);
    }

    #[test]
    fn canceled_or_multitouch_drag_cannot_dismiss_or_become_a_backdrop_tap() {
        let mut swipe = Swipe::default();
        swipe.start(2, 0.0, 0.0);
        assert_eq!(swipe.finish(3, 0.0, 150.0), None);
        swipe.track(2, 0.0, 95.0);
        swipe.cancel(2);
        assert_eq!(swipe.finish(2, 0.0, 150.0), None);
        assert!(swipe.suppress_click);

        swipe.start(2, 0.0, 0.0);
        swipe.interrupt();
        assert_eq!(swipe.finish(2, 0.0, 150.0), None);
        assert!(swipe.suppress_click);

        swipe.start(4, 0.0, 0.0);
        assert_eq!(swipe.finish(4, 3.0, 4.0), None);
        assert!(!swipe.suppress_click);
    }
}
