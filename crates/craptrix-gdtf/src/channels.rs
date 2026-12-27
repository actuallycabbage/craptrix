//! Which channels are pixels, and what to do with the rest.

use craptrix_core::project::{BitDepth, Component, FixedChannel};
use roxmltree::Node;

use crate::{
    Pixels, child, children,
    geometry::{Part, Tree},
};

/// More than any fixture has, by a lot.
const MAX_CHANNELS: usize = 100_000;

fn component(attribute: &str) -> Option<Component> {
    Some(match attribute {
        "ColorAdd_R" | "ColorRGB_Red" => Component::Red,
        "ColorAdd_G" | "ColorRGB_Green" => Component::Green,
        "ColorAdd_B" | "ColorRGB_Blue" => Component::Blue,
        "ColorAdd_W" | "ColorAdd_CW" => Component::White,
        "ColorAdd_WW" => Component::WarmWhite,
        "ColorAdd_RY" => Component::Amber,
        "ColorAdd_GY" => Component::Lime,
        "ColorAdd_C" => Component::Cyan,
        "ColorAdd_UV" => Component::Uv,
        other if other.starts_with("ColorAdd_") => Component::Off,
        _ => return None,
    })
}

/// What people call it, for colours.
fn plain(attribute: &str) -> &str {
    match attribute {
        "ColorAdd_R" => "Red",
        "ColorAdd_G" => "Green",
        "ColorAdd_B" => "Blue",
        "ColorAdd_W" => "White",
        "ColorAdd_WW" => "Warm White",
        "ColorAdd_CW" => "Cool White",
        "ColorAdd_RY" => "Amber",
        "ColorAdd_GY" => "Lime",
        "ColorAdd_C" => "Cyan",
        "ColorAdd_UV" => "UV",
        other => other,
    }
}

/// A channel of one part.
struct Channel<'a, 'i> {
    node: Node<'a, 'i>,
    attribute: &'a str,
    part: usize,
    /// Counted from 1, most significant first.
    addresses: Vec<usize>,
}

/// One part's colours, in a row.
struct Pixel {
    part: usize,
    first: usize,
    components: Vec<Component>,
    /// Channels per component.
    depth: usize,
}

impl Pixel {
    fn end(&self) -> usize {
        self.first + self.components.len() * self.depth
    }
}

pub fn read(mode: Node, tree: &Tree) -> Result<Pixels, String> {
    let channels = channels(mode, tree)?;
    let run = [true, false]
        .into_iter()
        .find_map(|in_color| best_run(&channels, tree, in_color))
        .ok_or("It has no channels for colour or brightness")??;
    let (Some(start), Some(end)) = (run.first().map(|p| p.first), run.last().map(Pixel::end))
    else {
        return Err("It has no pixels".into());
    };

    let mut notes = Vec::new();
    let components = usual_order(&run);
    if run.iter().any(|p| p.components != components) {
        notes.push(
            "The colours of some pixels are in another order, which is probably a mistake in the \
             file. They are all treated the same here."
                .into(),
        );
    }
    let parts: Vec<usize> = run.iter().map(|p| p.part).collect();
    let cells = tree.cells(&parts, &mut notes)?;
    let total = channels.iter().flat_map(|c| &c.addresses).max();
    let total = total.copied().unwrap_or(0);
    let unused = FixedChannel {
        value: 0,
        name: "Not used".into(),
    };
    let mut fixed = vec![unused; total];
    let mut left_dark = Vec::new();
    for channel in &channels {
        if (start..end).contains(&channel.addresses[0]) {
            continue;
        }
        let is_related = parts.iter().any(|p| {
            *p == channel.part
                || tree.is_inside(*p, channel.part)
                || tree.is_inside(channel.part, *p)
        });
        let (value, meaning) = held_at(channel, is_related);
        let name = tree.parts[channel.part].name;
        let is_light = channel.attribute == "Dimmer" || component(channel.attribute).is_some();
        if !is_related && is_light && !left_dark.contains(&name) {
            left_dark.push(name);
        }
        for (i, (address, value)) in channel.addresses.iter().zip(value).enumerate() {
            let mut label = format!("{name} {}", plain(channel.attribute));
            if i > 0 {
                label += " (fine)";
            } else if let Some(meaning) = &meaning {
                label += &format!(": {meaning}");
            }
            fixed[address - 1] = FixedChannel { value, name: label };
        }
    }
    if !left_dark.is_empty() {
        notes.push(format!("Kept dark: {}.", left_dark.join(", ")));
    }
    if components.contains(&Component::Off) {
        notes.push("Some of its colours are left off, as there is no match for them.".into());
    }
    let after = fixed.split_off(end - 1);
    fixed.truncate(start - 1);
    Ok(Pixels {
        components,
        bit_depth: match run[0].depth {
            1 => BitDepth::Eight,
            _ => BitDepth::Sixteen,
        },
        before: fixed,
        after,
        cells,
        notes,
    })
}

/// Every channel with an address, once for each place that it is in.
fn channels<'a, 'i>(mode: Node<'a, 'i>, tree: &Tree) -> Result<Vec<Channel<'a, 'i>>, String> {
    let mut found = Vec::new();
    let mut used_break = None;
    let list = child(mode, "DMXChannels").ok_or("It has no channels")?;
    for node in children(list, "DMXChannel") {
        let offsets: Vec<usize> = match node.attribute("Offset").map(str::trim) {
            None | Some("" | "None") => continue, // Doesn't take up a channel.
            Some(text) => text
                .split(',')
                .map(|n| n.trim().parse().ok().filter(|n| *n > 0))
                .collect::<Option<_>>()
                .ok_or_else(|| format!("Can't read the channel numbers {text:?}"))?,
        };
        let attribute = child(node, "LogicalChannel")
            .and_then(|c| c.attribute("Attribute"))
            .unwrap_or("NoFeature");
        let geometry = node.attribute("Geometry").unwrap_or_default();
        for (part, at) in tree.parts.iter().enumerate() {
            if at.name != geometry {
                continue;
            }
            let (number, shift) = shift(node.attribute("DMXBreak"), at);
            if *used_break.get_or_insert(number) != number {
                return Err("It needs more than one address, which profiles can't have".into());
            }
            let addresses: Vec<usize> = offsets.iter().map(|o| o + shift).collect();
            if addresses.iter().any(|a| *a > MAX_CHANNELS) {
                return Err("Its channel numbers are too high".into());
            }
            found.push(Channel {
                node,
                attribute,
                part,
                addresses,
            });
        }
    }
    Ok(found)
}

/// The group of addresses a channel is in, and how far references move it.
fn shift(wanted: Option<&str>, part: &Part) -> (u32, usize) {
    let own = part.breaks.last().and_then(|breaks| breaks.last());
    let number = match wanted.map(str::trim) {
        Some("Overwrite") => own.map_or(1, |b| b.number),
        Some(number) => number.parse().unwrap_or(1),
        None => 1,
    };
    let is_overwrite = wanted.map(str::trim) == Some("Overwrite");
    let innermost = part.breaks.len().saturating_sub(1);
    let offsets = part.breaks.iter().enumerate().map(|(i, breaks)| {
        // The last one is for overwriting, even if an earlier one has the
        // same number.
        let found = match is_overwrite && i == innermost {
            true => breaks.last(),
            false => breaks.iter().find(|b| b.number == number),
        };
        found.map_or(0, |b| b.offset.saturating_sub(1) as usize)
    });
    (number, offsets.sum())
}

/// The most pixels in a row, or the largest if there is a choice. Fixtures
/// often have colours for the whole of it as well as for each pixel.
fn best_run(
    channels: &[Channel],
    tree: &Tree,
    in_color: bool,
) -> Option<Result<Vec<Pixel>, String>> {
    let kind = |c: &Channel| match in_color {
        true => component(c.attribute),
        false => (c.attribute == "Dimmer").then_some(Component::Intensity),
    };
    let mut parts: Vec<Vec<(&Channel, Component)>> = Vec::new();
    parts.resize_with(tree.parts.len(), Vec::new);
    for channel in channels {
        if let Some(component) = kind(channel) {
            parts[channel.part].push((channel, component));
        }
    }
    let lit = parts.iter().filter(|p| !p.is_empty()).count();
    if lit == 0 {
        return None;
    }
    let mut pixels: Vec<Pixel> = parts.iter_mut().filter_map(|p| pixel(p)).collect();
    pixels.sort_by_key(|p| p.first);
    let mut runs: Vec<Vec<Pixel>> = Vec::new();
    for pixel in pixels {
        let follows = |run: &&mut Vec<Pixel>| {
            run.last().is_some_and(|last| {
                last.end() == pixel.first
                    && last.depth == pixel.depth
                    && has_same(&last.components, &pixel.components)
                    && !tree.is_inside(pixel.part, last.part)
                    && !tree.is_inside(last.part, pixel.part)
            })
        };
        match runs.last_mut().filter(follows) {
            Some(run) => run.push(pixel),
            None => runs.push(vec![pixel]),
        }
    }
    let area = |run: &[Pixel]| {
        let parts: Vec<usize> = run.iter().map(|p| p.part).collect();
        let cells = tree.cells(&parts, &mut Vec::new()).unwrap_or_default();
        cells.iter().map(|c| c.size.element_product()).sum::<f32>()
    };
    let best = runs.into_iter().max_by(|a, b| {
        let by_area = || area(a).total_cmp(&area(b));
        a.len().cmp(&b.len()).then_with(by_area)
    });
    let Some(best) = best else {
        return Some(Err(
            "The channels of each colour or pixel aren't next to each other".into(),
        ));
    };
    // The rest of the same pixels must be somewhere else then.
    let is_same = |i: usize| {
        let same = |p: &Pixel| tree.parts[p.part].name == tree.parts[i].name;
        !parts[i].is_empty() && best.iter().any(same) && !best.iter().any(|p| p.part == i)
    };
    if (0..parts.len()).any(is_same) {
        return Some(Err("There are other channels in between its pixels".into()));
    }
    Some(Ok(best))
}

/// Whether these are the same components, in any order.
fn has_same(a: &[Component], b: &[Component]) -> bool {
    let count = |all: &[Component], c| all.iter().filter(|other| **other == c).count();
    a.len() == b.len() && a.iter().all(|c| count(a, *c) == count(b, *c))
}

fn usual_order(run: &[Pixel]) -> Vec<Component> {
    let same = |p: &Pixel| run.iter().filter(|o| o.components == p.components).count();
    let usual = run.iter().max_by_key(|p| same(p));
    usual.map_or(Vec::new(), |p| p.components.clone())
}

fn pixel(channels: &mut [(&Channel, Component)]) -> Option<Pixel> {
    channels.sort_by_key(|(c, _)| c.addresses[0]);
    let (first, _) = channels.first()?;
    let depth = first.addresses.len();
    let start = first.addresses[0];
    let in_a_row = channels
        .iter()
        .flat_map(|(c, _)| &c.addresses)
        .copied()
        .eq(start..start + channels.len() * depth);
    let is_even = channels.iter().all(|(c, _)| c.addresses.len() == depth);
    (in_a_row && is_even && depth <= 2).then(|| Pixel {
        part: channels[0].0.part,
        first: start,
        components: channels.iter().map(|(_, component)| *component).collect(),
        depth,
    })
}

/// What to send on a channel that isn't part of the pixels, and what the file
/// calls that. `is_related` is whether it affects the pixels at all.
fn held_at(channel: &Channel, is_related: bool) -> (Vec<u8>, Option<String>) {
    let bytes = channel.addresses.len();
    let is_dimmer = channel.attribute == "Dimmer";
    if !is_related && (is_dimmer || component(channel.attribute).is_some()) {
        return (vec![0; bytes], None);
    }
    if is_dimmer {
        return (vec![255; bytes], None);
    }
    let functions: Vec<Node> = children(channel.node, "LogicalChannel")
        .flat_map(|logical| children(logical, "ChannelFunction"))
        .collect();
    let initial = channel.node.attribute("InitialFunction").and_then(|link| {
        let name = link.rsplit('.').next()?;
        let named = |f: &&Node| f.attribute("Name") == Some(name);
        functions.iter().find(named)
    });
    let default = initial
        .or(functions.first())
        .and_then(|f| f.attribute("Default"))
        .or(channel.node.attribute("Default"))
        .and_then(|v| dmx_value(v, bytes));
    let highlight = channel.node.attribute("Highlight");
    let highlight = highlight.and_then(|v| dmx_value(v, bytes));

    let sets = functions.iter().flat_map(|f| children(*f, "ChannelSet"));
    let mut sets: Vec<(Vec<u8>, &str)> = sets
        .filter_map(|s| {
            let from = dmx_value(s.attribute("DMXFrom")?, bytes)?;
            Some((from, s.attribute("Name").unwrap_or_default().trim()))
        })
        .collect();
    sets.sort_by(|a, b| a.0.cmp(&b.0));
    let called = |value: &[u8]| {
        let set = sets.iter().rfind(|(from, _)| from.as_slice() <= value);
        set.map_or("", |(_, name)| name)
    };
    let has = |name: &str, word: &str| name.to_lowercase().contains(word);
    let find = |is_wanted: &dyn Fn(&str) -> bool| {
        let set = sets.iter().find(|(_, name)| is_wanted(name));
        set.map(|(from, _)| from.clone())
    };

    let zero = || vec![0; bytes];
    let value = if channel.attribute.starts_with("Shutter") {
        let value = highlight.or(default).unwrap_or_else(zero);
        match has(called(&value), "close") {
            true => find(&|name| has(name, "open") && !has(name, "close")).unwrap_or(value),
            false => value,
        }
    } else if channel.attribute == "ColorMixMode" {
        // Otherwise the colour of the whole fixture can get mixed in.
        find(&|name| has(name, "pixel"))
            .or(default)
            .unwrap_or_else(zero)
    } else if component(channel.attribute).is_some() {
        highlight.or(default).unwrap_or_else(|| vec![255; bytes])
    } else {
        default.unwrap_or_else(zero)
    };
    let name = called(&value);
    let meaning = (!name.is_empty()).then(|| name.to_owned());
    (value, meaning)
}

/// `value/bytes`, for a channel of another size if need be. The bytes repeat to
/// fill it, unless there is an `s` at the end.
fn dmx_value(text: &str, bytes: usize) -> Option<Vec<u8>> {
    let (value, size) = text.trim().split_once('/')?;
    let (size, is_shifted) = match size.strip_suffix('s') {
        Some(size) => (size, true),
        None => (size, false),
    };
    let size: usize = size.parse().ok().filter(|size| (1..=8).contains(size))?;
    let value: u64 = value.trim().parse().ok()?;
    let own = &value.to_be_bytes()[8 - size..];
    let byte = |i: usize| match own.get(i) {
        Some(byte) => *byte,
        None if is_shifted => 0,
        None => own[i % size],
    };
    Some((0..bytes).map(byte).collect())
}
