//! Static parameters shared by the liquid morphology shader's view and shadow samples.

use bevy::{prelude::*, render::render_resource::ShaderType};

const PERIODS: [f32; 5] = [800.0, 400.0, 200.0, 100.0, 50.0];
const AMPLITUDES: [f32; 5] = [1.0, 0.5, 0.25, 0.125, 0.0625];

#[derive(Clone, Copy, ShaderType)]
pub(super) struct CumulusParameters {
    periods: Vec4,
    weights: Vec4,
    fine: Vec4,
    profile: Vec4,
    convection: Vec4,
}

impl CumulusParameters {
    pub(super) fn from_env() -> Self {
        let periods = list("PERIODS", PERIODS, 20.0..=4_000.0);
        let amplitudes = list("AMPLITUDES", AMPLITUDES, 0.0..=10.0);
        let weights = normalized(amplitudes);
        Self {
            periods: Vec4::from_slice(&periods[..4]),
            weights: Vec4::from_slice(&weights[..4]),
            fine: Vec4::new(
                periods[4],
                weights[4],
                f32::from(periods[0] == 2.0 * periods[1]),
                f32::from(periods[2] == 2.0 * periods[3]),
            ),
            profile: Vec4::new(
                scalar("EXTINCTION", 0.0095, 0.001, 0.060),
                scalar("BASE_RAMP", 0.061, 0.015, 0.18),
                scalar("TOP_RAMP", 0.56, 0.35, 0.88),
                scalar("EROSION", 5.2, 0.0, 12.0),
            ),
            convection: Vec4::new(
                scalar("CELL_PERIOD", 1_680.0, 800.0, 9_000.0),
                scalar("THRESHOLD", 0.675, 0.32, 0.84),
                scalar("CURL_METERS", 420.0, 0.0, 1_000.0),
                scalar("BILLOW_GAIN", 0.84, 0.0, 1.5),
            ),
        }
    }
}

fn scalar(name: &str, default: f32, min: f32, max: f32) -> f32 {
    std::env::var(format!("IGOR_CUMULUS_{name}"))
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite())
        .map_or(default, |value| value.clamp(min, max))
}

fn list(name: &str, default: [f32; 5], range: std::ops::RangeInclusive<f32>) -> [f32; 5] {
    std::env::var(format!("IGOR_CUMULUS_{name}"))
        .ok()
        .and_then(|value| {
            let values: [f32; 5] = value
                .split(',')
                .map(|part| part.trim().parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .ok()?
                .try_into()
                .ok()?;
            values
                .iter()
                .all(|value| range.contains(value))
                .then_some(values)
        })
        .unwrap_or(default)
}

fn normalized(amplitudes: [f32; 5]) -> [f32; 5] {
    let sum: f32 = amplitudes.iter().sum();
    if sum == 0.0 {
        return amplitudes;
    }
    amplitudes.map(|weight| weight / sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octave_weights_have_unit_sum_and_can_disable_all_octaves() {
        let weights = normalized(AMPLITUDES);
        assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(weights[1], 0.5 * weights[0]);
        assert_eq!(normalized([0.0; 5]), [0.0; 5]);
    }
}
