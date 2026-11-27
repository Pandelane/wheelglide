use std::time::Duration;

pub const PAD_WIDTH: i32 = 10_000;
pub const PAD_HEIGHT: i32 = 12_000;
pub const WHEEL_NOTCH: i32 = 120;
pub const FRAME_INTERVAL: Duration = Duration::from_millis(10);
const TOP: i32 = 1_000;
const BOTTOM: i32 = PAD_HEIGHT - TOP;
const MAX_PENDING: i32 = 20_000;
const MAX_FRAME_TRAVEL: i32 = 700;
const START_TRAVEL: i32 = 280;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame {
    Contact(i32),
    Lift(i32),
}

pub struct Motion {
    travel_per_notch: i32,
    frame_fraction: f64,
    pending: i32,
    position: Option<i32>,
}

impl Motion {
    pub fn new(travel_per_notch: i32, glide_ms: u32) -> Self {
        // The exponential curve spends about 95% of the remaining travel in one glide duration.
        let frame_fraction =
            1.0 - 0.05_f64.powf(FRAME_INTERVAL.as_millis() as f64 / f64::from(glide_ms));
        Self {
            travel_per_notch,
            frame_fraction,
            pending: 0,
            position: None,
        }
    }

    pub fn add_wheel(&mut self, delta: i16) {
        let distance = i32::from(delta) * self.travel_per_notch / WHEEL_NOTCH;
        if self.pending.signum() != distance.signum() {
            self.pending = 0;
        }
        self.pending = (self.pending + distance).clamp(-MAX_PENDING, MAX_PENDING);
    }

    pub fn cancel(&mut self) -> Option<Frame> {
        self.pending = 0;
        self.position.take().map(Frame::Lift)
    }

    pub fn next_frame(&mut self) -> Option<Frame> {
        let Some(position) = self.position else {
            if self.pending == 0 {
                return None;
            }
            let start = self.start_position();
            self.position = Some(start);
            return Some(Frame::Contact(start));
        };

        let distance = self.pending.abs();
        if distance == 0 {
            return self.position.take().map(Frame::Lift);
        }

        // Move past the pan recognition threshold promptly on a single notch.
        let minimum = if position == self.start_position() {
            START_TRAVEL
        } else {
            1
        };
        let travel = ((f64::from(distance) * self.frame_fraction).ceil() as i32)
            .clamp(minimum, MAX_FRAME_TRAVEL)
            .min(distance);
        let next = (position + travel * self.pending.signum()).clamp(TOP, BOTTOM);
        if next == position {
            return self.position.take().map(Frame::Lift);
        }
        self.pending -= next - position;
        self.position = Some(next);
        Some(Frame::Contact(next))
    }

    fn start_position(&self) -> i32 {
        if self.pending > 0 { TOP } else { BOTTOM }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::DEFAULT_GLIDE_MS;

    #[test]
    fn one_notch_eases_to_a_stop_and_lifts() {
        let mut motion = Motion::new(400, DEFAULT_GLIDE_MS);
        motion.add_wheel(120);

        assert_eq!(motion.next_frame(), Some(Frame::Contact(TOP)));
        assert_eq!(
            motion.next_frame(),
            Some(Frame::Contact(TOP + START_TRAVEL))
        );
        let mut previous = TOP + START_TRAVEL;
        let mut last_travel = START_TRAVEL;
        loop {
            match motion.next_frame() {
                Some(Frame::Contact(next)) => {
                    assert!((1..=last_travel).contains(&(next - previous)));
                    last_travel = next - previous;
                    previous = next;
                }
                Some(Frame::Lift(y)) => {
                    assert_eq!(y, TOP + 400);
                    break;
                }
                None => panic!("gesture stopped without lifting"),
            }
        }
        assert_eq!(motion.next_frame(), None);
    }

    #[test]
    fn another_notch_extends_the_active_gesture() {
        let mut motion = Motion::new(400, DEFAULT_GLIDE_MS);
        motion.add_wheel(120);
        assert_eq!(motion.next_frame(), Some(Frame::Contact(TOP)));
        assert_eq!(
            motion.next_frame(),
            Some(Frame::Contact(TOP + START_TRAVEL))
        );
        let Some(Frame::Contact(before_next_notch)) = motion.next_frame() else {
            panic!("gesture did not start gliding");
        };

        motion.add_wheel(120);

        let Some(Frame::Contact(after_next_notch)) = motion.next_frame() else {
            panic!("another notch interrupted the gesture");
        };
        assert!(after_next_notch - before_next_notch > before_next_notch - TOP - START_TRAVEL);
        let end = loop {
            match motion.next_frame() {
                Some(Frame::Contact(_)) => {}
                Some(Frame::Lift(y)) => break y,
                None => panic!("gesture stopped without lifting"),
            }
        };
        assert_eq!(end, TOP + 800);
    }

    #[test]
    fn longer_glide_spreads_the_same_travel_across_more_frames() {
        let [short, long] = [100, 320].map(|glide_ms| {
            let mut motion = Motion::new(400, glide_ms);
            motion.add_wheel(120);
            let contacts = std::iter::from_fn(|| motion.next_frame());
            contacts
                .inspect(|frame| {
                    if let Frame::Lift(position) = frame {
                        assert_eq!(*position, TOP + 400);
                    }
                })
                .count()
        });
        assert!(long >= short * 2, "short {short}, long {long}");
    }

    #[test]
    fn reversing_travel_discards_the_old_remainder() {
        let mut motion = Motion::new(400, DEFAULT_GLIDE_MS);
        motion.add_wheel(1200);
        for _ in 0..5 {
            assert!(matches!(motion.next_frame(), Some(Frame::Contact(_))));
        }
        let Some(Frame::Contact(before_reversal)) = motion.next_frame() else {
            panic!("expected an active gesture");
        };

        motion.add_wheel(-120);

        let Some(Frame::Contact(after_reversal)) = motion.next_frame() else {
            panic!("reversal should take effect in the next frame");
        };
        assert!(after_reversal < before_reversal);
        let end = std::iter::from_fn(|| motion.next_frame()).last();
        assert_eq!(end, Some(Frame::Lift(before_reversal - 400)));
    }

    #[test]
    fn reaching_the_edge_restarts_with_the_unspent_distance() {
        let mut motion = Motion::new(1600, DEFAULT_GLIDE_MS);
        motion.add_wheel(960);
        let mut total_travel = 0;
        let mut previous = None;
        let mut lifts = 0;

        while let Some(frame) = motion.next_frame() {
            match frame {
                Frame::Contact(y) => {
                    assert!((TOP..=BOTTOM).contains(&y));
                    if let Some(last) = previous.replace(y) {
                        total_travel += y - last;
                    }
                }
                Frame::Lift(y) => {
                    assert_eq!(previous.take(), Some(y));
                    lifts += 1;
                }
            }
        }
        assert_eq!(total_travel, 8 * 1600);
        assert_eq!(lifts, 2);
    }

    #[test]
    fn cancellation_lifts_and_discards_pending_travel() {
        let mut motion = Motion::new(1600, DEFAULT_GLIDE_MS);
        motion.add_wheel(-120);
        assert_eq!(motion.next_frame(), Some(Frame::Contact(BOTTOM)));
        assert_eq!(motion.cancel(), Some(Frame::Lift(BOTTOM)));
        assert_eq!(motion.next_frame(), None);
    }
}
