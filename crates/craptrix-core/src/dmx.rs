//! Turning light levels into DMX channel values.

use serde::Deserialize;

use crate::image::{linear_to_srgb, srgb_to_linear};

pub const UNIVERSE_SIZE: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Universe {
    pub number: u16,
    pub data: [u8; UNIVERSE_SIZE],
}

/// What a fixture does with the values it receives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Response {
    /// Light output is proportional to the value: most raw LED controllers.
    #[default]
    Linear,
    /// The fixture applies its own video-like curve, so send encoded values.
    Srgb,
    /// As `Srgb`, for a plain power curve.
    Gamma(f32),
}

impl Response {
    /// Maps a light level to the 0 to 1 value to send.
    pub fn encode(self, linear: f32) -> f32 {
        // NaN fails both comparisons in `clamp`, and is dealt with by `max`.
        let v = linear.clamp(0.0, 1.0).max(0.0);
        match self {
            Self::Linear => v,
            Self::Srgb => linear_to_srgb(v),
            Self::Gamma(gamma) => v.powf(1.0 / gamma),
        }
    }

    /// The light level that a fixture makes from a 0 to 1 value.
    pub fn decode(self, value: f32) -> f32 {
        match self {
            Self::Linear => value,
            Self::Srgb => srgb_to_linear(value),
            Self::Gamma(gamma) => value.powf(gamma),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_responses_and_survives_bad_values() {
        let to_8_bit = |r: Response, v| (r.encode(v) * 255.0).round() as u8;
        assert_eq!(to_8_bit(Response::Linear, 0.5), 128);
        assert_eq!(to_8_bit(Response::Srgb, 0.5), 188);
        assert_eq!(to_8_bit(Response::Gamma(2.0), 0.25), 128);
        assert_eq!(to_8_bit(Response::Linear, 7.0), 255);
        assert_eq!(to_8_bit(Response::Srgb, -1.0), 0);
        assert_eq!(Response::Srgb.encode(f32::NAN), 0.0);
    }
}
