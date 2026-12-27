//! Finding room for fixtures in the DMX address space.

use std::collections::HashSet;

use craptrix_core::{
    address::{Address, CHANNELS, end},
    project::{Mode, Project, UNIVERSES},
};

pub fn mode(project: &Project, i: usize) -> Option<&Mode> {
    let fixture = &project.fixtures[i];
    let modes = &project.profiles.get(&fixture.profile)?.modes;
    match &fixture.mode {
        None => modes.first(),
        Some(name) => modes.iter().find(|m| m.name == *name),
    }
}

/// Where a fixture would end if it started at `start`.
fn end_of(project: &Project, i: usize, start: u64) -> u64 {
    let split = project.fixtures[i].split_pixels;
    // With no telling how big it is, it still has a first channel.
    mode(project, i).map_or(start + 1, |mode| end(mode, split, start))
}

/// Channels from the first to after the last, of every fixture with an address.
pub fn spans(project: &Project) -> Vec<(u64, u64, usize)> {
    let mut spans: Vec<_> = project
        .fixtures
        .iter()
        .enumerate()
        .filter_map(|(i, fixture)| {
            let start = fixture.address?.position();
            Some((start, end_of(project, i, start), i))
        })
        .collect();
    spans.sort_unstable();
    spans
}

/// Fixtures that share channels with another.
pub fn clashes(project: &Project) -> HashSet<usize> {
    let mut found = HashSet::new();
    let mut furthest: Option<(u64, usize)> = None;
    for (start, end, i) in spans(project) {
        if let Some((taken, other)) = furthest
            && start < taken
        {
            found.extend([i, other]);
        }
        if furthest.is_none_or(|(taken, _)| end > taken) {
            furthest = Some((end, i));
        }
    }
    found
}

/// Who is in the way of `fixtures` going to these addresses, if anyone.
pub fn in_the_way(
    project: &Project,
    fixtures: &[usize],
    addresses: &[Option<Address>],
) -> Option<usize> {
    let mut after = project.clone();
    for (i, address) in fixtures.iter().zip(addresses) {
        after.fixtures[*i].address = *address;
    }
    let clashing = clashes(&after);
    let mut others: Vec<usize> = clashing.iter().copied().collect();
    others.sort_unstable();
    let other = others.iter().find(|i| !fixtures.contains(i));
    other.or(others.first()).copied()
}

/// Moves on to where a fixture can start without being cut by the end of a
/// universe. Those too big for one start a universe of their own.
fn tidy_start(project: &Project, i: usize, from: u64) -> u64 {
    let size = end_of(project, i, 0);
    if from % CHANNELS + size > CHANNELS {
        from.next_multiple_of(CHANNELS)
    } else {
        from
    }
}

/// Addresses for fixtures one after another, the first exactly at `first`.
/// `None` is past the last universe.
pub fn in_a_row(project: &Project, fixtures: &[usize], first: Address) -> Vec<Option<Address>> {
    let mut next = first.position();
    let place = |(n, i): (usize, &usize)| {
        let start = match n {
            0 => next,
            _ => tidy_start(project, *i, next),
        };
        next = end_of(project, *i, start);
        Address::at(next.saturating_sub(1)).and(Address::at(start))
    };
    fixtures.iter().enumerate().map(place).collect()
}

/// The next places where each of `fixtures` fits, from `from` on.
pub fn next_free(project: &Project, fixtures: &[usize], from: u64) -> Vec<Option<Address>> {
    let mut taken = spans(project);
    taken.retain(|(_, _, i)| !fixtures.contains(i));
    let mut taken = taken.into_iter().peekable();
    let mut next = from;
    let place = |i: &usize| {
        let mut start = tidy_start(project, *i, next);
        while let Some((other, end, _)) = taken.peek().copied() {
            if end > start {
                if end_of(project, *i, start) <= other {
                    break;
                }
                start = tidy_start(project, *i, end);
            }
            taken.next();
        }
        next = end_of(project, *i, start);
        Address::at(next.saturating_sub(1)).and(Address::at(start))
    };
    fixtures.iter().map(place).collect()
}

/// Where the held fixture goes if it is dragged to `to`: beside a neighbour if
/// that is within `snap` channels, and not across the end of a universe if it
/// fits in one.
fn landing(project: &Project, moving: &[usize], held: usize, to: u64, snap: u64) -> u64 {
    let to = to.max(beginning());
    let size = end_of(project, held, 0);
    let is_cut = |start: u64| size <= CHANNELS && start % CHANNELS + size > CHANNELS;
    if snap > 0 {
        let mut edges = vec![(to + CHANNELS / 2) / CHANNELS * CHANNELS];
        for (start, end, i) in spans(project) {
            if !moving.contains(&i) {
                edges.extend([end, start.saturating_sub(size)]);
            }
        }
        // Or it would be hard to get away from where it is.
        if let Some(now) = project.fixtures[held].address {
            edges.retain(|e| *e != now.position());
        }
        edges.retain(|e| e.abs_diff(to) <= snap && *e >= beginning() && !is_cut(*e));
        if let Some(edge) = edges.into_iter().min_by_key(|e| e.abs_diff(to)) {
            return edge;
        }
    }
    if !is_cut(to) {
        return to;
    }
    let next = to.next_multiple_of(CHANNELS);
    let back = next - size;
    if to - back <= next - to { back } else { next }
}

/// Where `fixtures` go if the one that is held is dragged to `to`. The others
/// keep their distance, except that they aren't cut by the end of a universe
/// either. If the held one has no address yet, only others without go along,
/// one after another. `None` if there isn't room.
pub fn moved(
    project: &Project,
    fixtures: &[usize],
    held: usize,
    to: u64,
    snap: u64,
) -> Option<Vec<(usize, Address)>> {
    let address = |i: usize| project.fixtures[i].address;
    let Some(old) = address(held) else {
        let mut new: Vec<usize> = fixtures.to_vec();
        new.retain(|i| address(*i).is_none());
        let first = landing(project, &new, *new.first()?, to, snap);
        let row = in_a_row(project, &new, Address::at(first)?);
        let row = new.iter().zip(row).map(|(i, a)| Some((*i, a?)));
        return row.collect();
    };
    let mut moving: Vec<(u64, usize)> = fixtures
        .iter()
        .filter_map(|i| Some((address(*i)?.position(), *i)))
        .collect();
    moving.sort_unstable();
    let to = landing(project, fixtures, held, to, snap);
    let (first, _) = *moving.first()?;
    // Whatever is in front has to stay on the first universe.
    let to = to.max(beginning() + (old.position() - first));
    let mut late = 0;
    let place = |(start, i): (u64, usize)| {
        let size = end_of(project, i, 0);
        let cut = |start: u64| start % CHANNELS + size > CHANNELS;
        let mut new = start + to + late - old.position();
        // One that was cut already is meant to be.
        if size <= CHANNELS && cut(new) && !cut(start) {
            let next = new.next_multiple_of(CHANNELS);
            late += next - new;
            new = next;
        }
        Address::at(end_of(project, i, new) - 1)?;
        Some((i, Address::at(new)?))
    };
    moving.into_iter().map(place).collect()
}

/// The very first position there is.
pub fn beginning() -> u64 {
    u64::from(*UNIVERSES.start()) * CHANNELS
}

/// Where `fixtures` fit in universes that nothing else uses.
pub fn next_universe(project: &Project, fixtures: &[usize]) -> Vec<Option<Address>> {
    let mut taken = spans(project);
    taken.retain(|(_, _, i)| !fixtures.contains(i));
    let mut universe = *UNIVERSES.start();
    loop {
        let first = Address {
            universe,
            channel: 1,
        };
        let row = in_a_row(project, fixtures, first);
        let last = fixtures.iter().zip(&row).next_back();
        let Some((i, Some(address))) = last else {
            return row;
        };
        let end = end_of(project, *i, address.position()).next_multiple_of(CHANNELS);
        let start = first.position();
        let conflicts = taken.iter().filter(|(a, b, _)| *a < end && *b > start);
        let Some(after) = conflicts.map(|(_, b, _)| *b).max() else {
            return row;
        };
        match Address::at(after.next_multiple_of(CHANNELS)) {
            Some(address) => universe = address.universe,
            None => return vec![None; fixtures.len()],
        }
    }
}

/// The ID for a new fixture.
pub fn next_id(project: &Project) -> u32 {
    let ids: Vec<u32> = project.fixtures.iter().map(|f| f.id).collect();
    craptrix_core::project::next_id(&ids)
}
