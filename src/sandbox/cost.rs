//! Price table and the guardrail math printed before anything starts.

/// Modal list prices, USD per second (modal.com/pricing, read 2026-12-10).
/// GPU only: Sandbox CPU and RAM are billed on top.
const MODAL_GPU_PER_SEC: &[(&str, f64)] = &[
    ("T4", 0.000150),
    ("L4", 0.000206),
    ("A10", 0.000275),
    ("L40S", 0.000553),
    ("A100-80GB", 0.000747),
    ("H100", 0.001192),
];

/// Modal sandboxes live at most 24 h.
pub const MAX_HOURS_CAP: f64 = 24.0;
pub const DEFAULT_MAX_HOURS: f64 = 4.0;
pub const DEFAULT_IDLE_MINS: u32 = 20;
/// Worst-case spend above this needs `--yes`.
pub const CONFIRM_ABOVE_USD: f64 = 5.0;

pub fn modal_hourly_usd(gpu: &str) -> Option<f64> {
    let g = gpu.to_ascii_uppercase();
    MODAL_GPU_PER_SEC
        .iter()
        .find(|(n, _)| *n == g)
        .map(|(_, per_sec)| per_sec * 3600.0)
}

pub fn gpu_names() -> Vec<&'static str> {
    MODAL_GPU_PER_SEC.iter().map(|(n, _)| *n).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub hourly: Option<f64>,
    pub max_hours: f64,
    /// Worst case: the hard stop reached.
    pub max_total: Option<f64>,
}

pub fn estimate(hourly: Option<f64>, max_hours: f64) -> Estimate {
    Estimate {
        hourly,
        max_hours,
        max_total: hourly.map(|h| h * max_hours),
    }
}

impl Estimate {
    /// An unknown price always asks: the cap cannot be shown.
    pub fn needs_confirm(&self) -> bool {
        self.max_total.is_none_or(|t| t > CONFIRM_ABOVE_USD)
    }

    pub fn describe(&self) -> String {
        match (self.hourly, self.max_total) {
            (Some(h), Some(t)) => format!(
                "GPU ${h:.2}/h (CPU and RAM extra); hard stop after {:.1} h, at most ${t:.2} of GPU time",
                self.max_hours
            ),
            _ => format!(
                "GPU price unknown; hard stop after {:.1} h",
                self.max_hours
            ),
        }
    }
}

pub fn parse_max_hours(raw: Option<&str>) -> Result<f64, String> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_MAX_HOURS);
    };
    let h: f64 = raw
        .trim_end_matches('h')
        .parse()
        .map_err(|_| format!("--max-hours \"{raw}\" is not a number"))?;
    if !h.is_finite() || h <= 0.0 || h > MAX_HOURS_CAP {
        return Err(format!(
            "--max-hours must be above 0 and at most {MAX_HOURS_CAP}"
        ));
    }
    Ok(h)
}

/// `20m`, `1h`, or bare minutes. Zero is refused: an idle stop is not optional.
pub fn parse_idle_mins(raw: Option<&str>) -> Result<u32, String> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_IDLE_MINS);
    };
    let (num, mult) = match raw.strip_suffix('h') {
        Some(n) => (n, 60),
        None => (raw.strip_suffix('m').unwrap_or(raw), 1),
    };
    let n: u32 = num
        .parse()
        .map_err(|_| format!("--idle-stop \"{raw}\" is not like 20m or 1h"))?;
    match n.checked_mul(mult) {
        Some(m) if m > 0 => Ok(m),
        _ => Err("--idle-stop must be at least 1m".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l4_hourly_matches_the_per_second_price() {
        let h = modal_hourly_usd("l4").unwrap();
        assert!((h - 0.7416).abs() < 1e-6, "{h}");
    }

    #[test]
    fn worst_case_is_hourly_times_max_hours() {
        let e = estimate(modal_hourly_usd("H100"), 4.0);
        assert!((e.max_total.unwrap() - 4.0 * 0.001192 * 3600.0).abs() < 1e-9);
    }

    #[test]
    fn confirmation_threshold_and_unknown_price() {
        assert!(!estimate(Some(0.74), 4.0).needs_confirm());
        assert!(estimate(Some(4.29), 4.0).needs_confirm());
        assert!(estimate(None, 1.0).needs_confirm());
    }

    #[test]
    fn max_hours_is_bounded() {
        assert_eq!(parse_max_hours(None).unwrap(), 4.0);
        assert_eq!(parse_max_hours(Some("2h")).unwrap(), 2.0);
        assert!(parse_max_hours(Some("0")).is_err());
        assert!(parse_max_hours(Some("25")).is_err());
        assert!(parse_max_hours(Some("abc")).is_err());
        assert!(parse_max_hours(Some("NaN")).is_err());
    }

    #[test]
    fn idle_stop_forms() {
        assert_eq!(parse_idle_mins(None).unwrap(), 20);
        assert_eq!(parse_idle_mins(Some("90")).unwrap(), 90);
        assert_eq!(parse_idle_mins(Some("2h")).unwrap(), 120);
        assert!(parse_idle_mins(Some("0m")).is_err());
        assert!(parse_idle_mins(Some("x")).is_err());
    }
}
