//! Sharing a colour out between a fixture's LEDs.
//!
//! Every extra LED takes over as much of the light as it can make by itself,
//! and red, green and blue make up the rest. Adding up what each LED emits
//! gives back the colour that was asked for.

use glam::Vec3;

use crate::project::Component;

/// What LEDs look like, in linear sRGB with the strongest part at 1. LEDs vary
/// from maker to maker, and some of these are really more saturated than sRGB
/// can express, so they are only typical.
const WARM_WHITE: Vec3 = Vec3::new(1.0, 0.456, 0.147); // 3000 K
const AMBER: Vec3 = Vec3::new(1.0, 0.3, 0.0);
const LIME: Vec3 = Vec3::new(0.5, 1.0, 0.0);
const CYAN: Vec3 = Vec3::new(0.0, 1.0, 0.7);
/// How much red there is in violet, for each part of blue.
const VIOLET_RED: f32 = 0.216;

/// Which of the LEDs that need working out a fixture has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emitters {
    white: bool,
    warm: bool,
    amber: bool,
    lime: bool,
    cyan: bool,
    /// Nothing but UV, so that is what it should look like.
    only_uv: bool,
}

/// How bright each LED should be.
pub struct Levels {
    light: Vec3,
    /// What is left for red, green and blue.
    rest: Vec3,
    white: f32,
    warm: f32,
    amber: f32,
    lime: f32,
    cyan: f32,
}

/// Moves as much as possible of `light` over to an LED of this colour.
fn take(light: &mut Vec3, color: Vec3, limit: f32) -> f32 {
    let most = |i: usize| {
        if color[i] > 0.0 {
            light[i] / color[i]
        } else {
            f32::INFINITY
        }
    };
    let level = most(0).min(most(1)).min(most(2)).min(limit).max(0.0);
    *light = (*light - color * level).max(Vec3::ZERO);
    level
}

impl Emitters {
    pub fn new(components: &[Component]) -> Self {
        let has = |c| components.contains(&c);
        Self {
            white: has(Component::White),
            warm: has(Component::WarmWhite),
            amber: has(Component::Amber),
            lime: has(Component::Lime),
            cyan: has(Component::Cyan),
            only_uv: has(Component::Uv)
                && components
                    .iter()
                    .all(|c| matches!(c, Component::Uv | Component::Off)),
        }
    }

    pub fn mix(&self, light: Vec3) -> Levels {
        let mut rest = light;
        let mut give = |has: bool, color, limit: f32| match has {
            true => take(&mut rest, color, limit.min(1.0)),
            false => 0.0,
        };
        // Whites go first: they make most of the light in pale colours, and
        // the others are only wanted for what is left. Next to a plain white,
        // warm white is just for what makes the light warm.
        let warmth = if self.white {
            let missing = (light.x - light) / (Vec3::ONE - WARM_WHITE);
            missing.y.max(missing.z).max(0.0)
        } else {
            1.0
        };
        let warm = give(self.warm, WARM_WHITE, warmth);
        let white = give(self.white, Vec3::ONE, 1.0);
        let amber = give(self.amber, AMBER, 1.0);
        let lime = give(self.lime, LIME, 1.0);
        let cyan = give(self.cyan, CYAN, 1.0);
        Levels {
            light,
            rest,
            white,
            warm,
            amber,
            lime,
            cyan,
        }
    }

    /// The light that one LED makes at full.
    pub fn color(&self, component: Component) -> Vec3 {
        match component {
            Component::Red => Vec3::X,
            Component::Green => Vec3::Y,
            Component::Blue => Vec3::Z,
            Component::White | Component::Intensity => Vec3::ONE,
            Component::WarmWhite => WARM_WHITE,
            Component::Amber => AMBER,
            Component::Lime => LIME,
            Component::Cyan => CYAN,
            Component::Uv if self.only_uv => Vec3::new(VIOLET_RED, 0.0, 1.0),
            // Hardly visible next to the others.
            Component::Uv | Component::Off => Vec3::ZERO,
        }
    }
}

impl Levels {
    pub fn get(&self, component: Component) -> f32 {
        match component {
            Component::Red => self.rest.x,
            Component::Green => self.rest.y,
            Component::Blue => self.rest.z,
            Component::White => self.white,
            Component::WarmWhite => self.warm,
            Component::Amber => self.amber,
            Component::Lime => self.lime,
            Component::Cyan => self.cyan,
            Component::Intensity => self.light.dot(Vec3::new(0.2126, 0.7152, 0.0722)),
            Component::Uv => violet(self.light),
            Component::Off => 0.0,
        }
    }
}

/// How violet a colour is. Fades to nothing towards blue, magenta and white.
fn violet(light: Vec3) -> f32 {
    let pure = light - light.min_element();
    let from_blue = pure.x / VIOLET_RED;
    let from_magenta = (pure.z - pure.x) / (1.0 - VIOLET_RED);
    from_blue.min(from_magenta).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Component::*;

    fn levels(components: &[Component], light: [f32; 3]) -> Vec<f32> {
        let mixed = Emitters::new(components).mix(light.into());
        let round = |c: &Component| (mixed.get(*c) * 1000.0).round() / 1000.0;
        components.iter().map(round).collect()
    }

    /// Every colour in steps of a tenth.
    fn colors() -> impl Iterator<Item = Vec3> {
        (0..11 * 11 * 11)
            .map(|i| Vec3::new((i % 11) as f32, (i / 11 % 11) as f32, (i / 121) as f32) / 10.0)
    }

    #[test]
    fn leds_add_up_to_the_colour_asked_for() {
        let extras = [White, WarmWhite, Amber, Lime, Cyan, Uv];
        for chosen in 0..1 << extras.len() {
            let mut components = vec![Red, Green, Blue];
            components.extend(
                (0..extras.len())
                    .filter(|i| chosen >> i & 1 == 1)
                    .map(|i| extras[i]),
            );
            let emitters = Emitters::new(&components);
            for light in colors() {
                let mixed = emitters.mix(light);
                let made: Vec3 = components
                    .iter()
                    .map(|c| emitters.color(*c) * mixed.get(*c))
                    .sum();
                assert!(
                    made.abs_diff_eq(light, 1e-4),
                    "{components:?} made {made}, not {light}"
                );
                for c in &components {
                    let level = mixed.get(*c);
                    assert!(
                        (0.0..=1.0001).contains(&level),
                        "{c:?} at {level} for {light}"
                    );
                }
            }
        }
    }

    #[test]
    fn nearby_colours_get_nearby_levels() {
        let all = [Red, Green, Blue, White, WarmWhite, Amber, Lime, Cyan, Uv];
        let emitters = Emitters::new(&all);
        for light in colors() {
            for step in [Vec3::X, Vec3::Y, Vec3::Z] {
                let (a, b) = (emitters.mix(light), emitters.mix(light + step * 0.001));
                for c in all {
                    let change = (a.get(c) - b.get(c)).abs();
                    assert!(change < 0.02, "{c:?} jumps by {change} at {light}");
                }
            }
        }
    }

    #[test]
    fn each_led_gets_its_own_colour() {
        let rgbwa = [Red, Green, Blue, White, Amber];
        assert_eq!(levels(&rgbwa, [1.0, 1.0, 1.0]), [0.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(levels(&rgbwa, [1.0, 0.3, 0.0]), [0.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(levels(&rgbwa, [1.0, 0.0, 0.0]), [1.0, 0.0, 0.0, 0.0, 0.0]);

        let whites = [WarmWhite, White];
        assert_eq!(levels(&whites, [1.0, 1.0, 1.0]), [0.0, 1.0]);
        assert_eq!(levels(&whites, [1.0, 0.456, 0.147]), [1.0, 0.0]);
        // Halfway between the two.
        assert_eq!(levels(&whites, [1.0, 0.728, 0.5735]), [0.5, 0.5]);
        assert_eq!(levels(&[WarmWhite], [1.0, 1.0, 1.0]), [1.0]);
    }

    #[test]
    fn uv_follows_violet_only() {
        for (light, level) in [
            ([0.216, 0.0, 1.0], 1.0),
            ([0.108, 0.0, 0.5], 0.5),
            ([0.0, 0.0, 1.0], 0.0),
            ([1.0, 0.0, 1.0], 0.0),
            ([1.0, 0.0, 0.0], 0.0),
            ([1.0, 1.0, 1.0], 0.0),
        ] {
            assert_eq!(levels(&[Uv], light), [level], "{light:?}");
        }
    }

    #[test]
    fn a_boosted_colour_spills_over_into_the_others() {
        assert_eq!(
            levels(&[Red, Green, Blue, White], [1.5, 1.5, 1.5]),
            [0.5, 0.5, 0.5, 1.0]
        );
    }
}
