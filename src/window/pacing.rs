use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) struct Quality {
    pub period: Duration,
    pub scale: f32,
}

const QUALITY: [Quality; 4] = [
    Quality {
        period: Duration::from_micros(33_333),
        scale: 1.0,
    },
    Quality {
        period: Duration::from_micros(33_333),
        scale: 0.75,
    },
    Quality {
        period: Duration::from_millis(50),
        scale: 0.625,
    },
    Quality {
        period: Duration::from_micros(66_667),
        scale: 0.5,
    },
];

#[derive(Default)]
pub(super) struct Pacing {
    level: usize,
    debt: u8,
    healthy: Duration,
}

impl Pacing {
    pub fn quality(&self) -> Quality {
        QUALITY[self.level]
    }

    pub fn reset_observations(&mut self) {
        self.debt = 0;
        self.healthy = Duration::ZERO;
    }

    pub fn observe(&mut self, elapsed: Duration, gpu_busy: bool) {
        // Ignore sleep and non-drawable intervals rather than treating them
        // as gameplay pressure. Busy submissions are real outstanding work.
        if !gpu_busy && elapsed >= Duration::from_millis(500) {
            self.reset_observations();
            return;
        }
        if gpu_busy || elapsed > self.quality().period + Duration::from_millis(12) {
            self.debt = self.debt.saturating_add(2);
            self.healthy = Duration::ZERO;
            if self.debt >= 10 {
                self.level = (self.level + 1).min(QUALITY.len() - 1);
                self.reset_observations();
            }
        } else {
            self.debt = self.debt.saturating_sub(1);
            if self.level != 0 {
                self.healthy += elapsed;
                if self.healthy >= Duration::from_secs(6) {
                    self.level -= 1;
                    self.reset_observations();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_pressure_sheds_resolution_before_cadence_and_recovers_slowly() {
        let mut pacing = Pacing::default();
        pacing.observe(Duration::from_millis(70), false);
        for _ in 0..12 {
            pacing.observe(Duration::from_millis(34), false);
        }
        assert_eq!(
            pacing.quality().scale,
            1.0,
            "one miss must not shrink the frame"
        );
        for level in 1..=3 {
            for _ in 0..5 {
                pacing.observe(Duration::from_millis(73), true);
            }
            assert_eq!(pacing.quality().scale, QUALITY[level].scale);
            assert_eq!(pacing.quality().period, QUALITY[level].period);
        }
        for _ in 0..59 {
            pacing.observe(Duration::from_millis(67), false);
        }
        assert_eq!(pacing.quality().scale, 0.5, "no rapid quality oscillation");
        for _ in 0..31 {
            pacing.observe(Duration::from_millis(67), false);
        }
        assert_eq!(
            pacing.quality().scale,
            0.625,
            "recover only one tier at a time"
        );
    }

    #[test]
    fn drawable_lateness_matters_but_a_suspended_window_does_not_count() {
        let mut pacing = Pacing::default();
        for _ in 0..8 {
            pacing.observe(Duration::from_secs(2), false);
        }
        assert_eq!(pacing.quality().scale, 1.0);
        for _ in 0..5 {
            pacing.observe(Duration::from_millis(55), false);
        }
        assert_eq!(pacing.quality().scale, 0.75);
    }
}
