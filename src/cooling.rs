//! Advisory fan curve only. This module cannot write hardware settings.
//! See docs/cooling.md for rationale and limitations.

/// CPU-package-temperature points for a conservative balanced 360 mm
/// radiator profile. Actual PWM-to-RPM response must be measured.
pub const FAN_CURVE: [(f64, f64); 4] = [(40.0, 35.0), (55.0, 50.0), (70.0, 67.0), (85.0, 100.0)];

pub fn recommended_pwm(temp: f64) -> Option<f64> {
    if !temp.is_finite() || !(-20.0..=150.0).contains(&temp) {
        return None;
    }
    if temp <= FAN_CURVE[0].0 {
        return Some(FAN_CURVE[0].1);
    }
    for pair in FAN_CURVE.windows(2) {
        let [(lo, a), (hi, b)] = pair else {
            unreachable!()
        };
        if temp <= *hi {
            return Some(a + (b - a) * (temp - lo) / (hi - lo));
        }
    }
    Some(100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monotonic_and_bounded() {
        for (t, pwm) in FAN_CURVE {
            assert_eq!(recommended_pwm(t), Some(pwm));
        }
        assert_eq!(recommended_pwm(33.0), Some(35.0));
        assert_eq!(recommended_pwm(100.0), Some(100.0));
        assert!(recommended_pwm(f64::NAN).is_none());
        assert!(recommended_pwm(200.0).is_none());
        let values = (0..=100)
            .map(|t| recommended_pwm(f64::from(t)).unwrap())
            .collect::<Vec<_>>();
        assert!(values.windows(2).all(|p| p[0] <= p[1]));
    }
}
