//! Small changes to a project's TOML that leave the rest of it, comments and
//! layout included, exactly as its author wrote it.
//!
//! Everything can be written as `[[tables]]` or `{ inline = "tables" }`, so
//! all of this works on either.

use At::{Key, Nth};
use craptrix_core::project::{Port, fill_ids};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

/// One step on the way to something in the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At<'a> {
    Key(&'a str),
    Nth(usize),
}

pub fn fixture(i: usize) -> [At<'static>; 2] {
    [Key("fixtures"), Nth(i)]
}

pub fn group(i: usize) -> [At<'static>; 2] {
    [Key("groups"), Nth(i)]
}

pub fn arrangement(i: usize) -> [At<'static>; 3] {
    [Key("groups"), Nth(i), Key("arrangement")]
}

pub fn zone(i: usize) -> [At<'static>; 2] {
    [Key("zones"), Nth(i)]
}

pub fn source(name: &str) -> [At<'_>; 2] {
    [Key("sources"), Key(name)]
}

pub fn node(i: usize) -> [At<'static>; 2] {
    [Key("nodes"), Nth(i)]
}

enum Node<'a> {
    Item(&'a mut Item),
    Table(&'a mut Table),
    Value(&'a mut Value),
}

impl<'a> Node<'a> {
    fn find(doc: &'a mut DocumentMut, path: &[At]) -> Option<Self> {
        path.iter()
            .try_fold(Self::Item(doc.as_item_mut()), |node, at| node.step(*at))
    }

    fn step(self, at: At) -> Option<Self> {
        match (self, at) {
            (Self::Item(item), Key(key)) => item.as_table_like_mut()?.get_mut(key).map(Self::Item),
            (Self::Table(table), Key(key)) => table.get_mut(key).map(Self::Item),
            (Self::Value(value), Key(key)) => {
                value.as_inline_table_mut()?.get_mut(key).map(Self::Value)
            }
            (Self::Item(Item::ArrayOfTables(tables)), Nth(n)) => tables.get_mut(n).map(Self::Table),
            (Self::Item(item), Nth(n)) => item.as_array_mut()?.get_mut(n).map(Self::Value),
            (Self::Value(value), Nth(n)) => value.as_array_mut()?.get_mut(n).map(Self::Value),
            (Self::Table(_), Nth(_)) => None,
        }
    }

    fn into_table(self) -> Option<&'a mut dyn TableLike> {
        match self {
            Self::Item(item) => item.as_table_like_mut(),
            Self::Table(table) => Some(table),
            Self::Value(value) => value
                .as_inline_table_mut()
                .map(|table| table as &mut dyn TableLike),
        }
    }

    fn into_array(self) -> Option<&'a mut Array> {
        match self {
            Self::Item(item) => item.as_array_mut(),
            Self::Table(_) => None,
            Self::Value(value) => value.as_array_mut(),
        }
    }
}

/// Rounded to a tenth of a millimetre, or the like, and tidy when whole.
pub fn number(v: f32) -> Value {
    let rounded = (v as f64 * 1e4).round() / 1e4;
    if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
        (rounded as i64).into()
    } else {
        rounded.into()
    }
}

pub fn numbers(values: &[f32]) -> Value {
    Value::Array(values.iter().map(|v| number(*v)).collect())
}

pub fn inline<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::InlineTable(entries.into_iter().collect::<InlineTable>())
}

/// Sets `key` in the table at `path`, keeping any comment next to it.
pub fn set(doc: &mut DocumentMut, path: &[At], key: &str, value: impl Into<Value>) {
    let Some(table) = Node::find(doc, path).and_then(Node::into_table) else {
        return;
    };
    let mut value = value.into();
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(existing) => {
            *value.decor_mut() = existing.decor().clone();
            *existing = value;
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}

/// As [`set`], but doesn't clutter the file with a default nobody wrote.
pub fn set_unless_default(
    doc: &mut DocumentMut,
    path: &[At],
    key: &str,
    value: impl Into<Value>,
    is_default: bool,
) {
    let present = Node::find(doc, path)
        .and_then(Node::into_table)
        .is_some_and(|table| table.contains_key(key));
    if present || !is_default {
        set(doc, path, key, value);
    }
}

pub fn unset(doc: &mut DocumentMut, path: &[At], key: &str) {
    if let Some(table) = Node::find(doc, path).and_then(Node::into_table) {
        table.remove(key);
    }
}

/// A copy of the table at `path`, without whatever is around it.
pub fn table(doc: &mut DocumentMut, path: &[At]) -> Option<Table> {
    let mut copy = match Node::find(doc, path)? {
        Node::Table(table) | Node::Item(Item::Table(table)) => table.clone(),
        Node::Item(Item::Value(Value::InlineTable(table))) => table.clone().into_table(),
        Node::Value(Value::InlineTable(table)) => table.clone().into_table(),
        _ => return None,
    };
    // Otherwise it would print next to the original, comments and all.
    copy.set_position(None);
    copy.decor_mut().clear();
    Some(copy)
}

/// The names of everything in a table.
pub fn keys(doc: &mut DocumentMut, path: &[At]) -> Vec<String> {
    let table = Node::find(doc, path).and_then(Node::into_table);
    table.map_or(Vec::new(), |table| {
        table.iter().map(|(key, _)| key.to_owned()).collect()
    })
}

/// Adds a table to the end of the list called `key` in the table at `path`.
pub fn append(doc: &mut DocumentMut, path: &[At], key: &str, mut table: Table) {
    // An inline parent can only hold inline children.
    let inline_parent = matches!(Node::find(doc, path), Some(Node::Value(_)));
    let Some(parent) = Node::find(doc, path).and_then(Node::into_table) else {
        return;
    };
    match parent.get_mut(key) {
        Some(Item::ArrayOfTables(tables)) => {
            table.decor_mut().set_prefix("\n");
            tables.push(table);
        }
        Some(item) => {
            if let Some(array) = item.as_array_mut() {
                array.push(table.into_inline_table());
            }
        }
        None if inline_parent => {
            let array = Array::from_iter([table.into_inline_table()]);
            parent.insert(key, Item::Value(Value::Array(array)));
        }
        None => {
            table.decor_mut().set_prefix("\n");
            let mut tables = ArrayOfTables::new();
            tables.push(table);
            parent.insert(key, Item::ArrayOfTables(tables));
        }
    }
}

/// Removes item `i` of the list called `key` in the table at `path`.
pub fn remove(doc: &mut DocumentMut, path: &[At], key: &str, i: usize) {
    let Some(parent) = Node::find(doc, path).and_then(Node::into_table) else {
        return;
    };
    match parent.get_mut(key) {
        Some(Item::ArrayOfTables(tables)) if i < tables.len() => {
            tables.remove(i);
        }
        Some(item) => {
            if let Some(array) = item.as_array_mut().filter(|a| i < a.len()) {
                array.remove(i);
            }
        }
        None => {}
    }
}

/// Writes down the IDs of fixtures that don't have one in the file yet, which are
/// those that they got when it was read.
pub fn write_ids(doc: &mut DocumentMut) {
    let mut ids = Vec::new();
    while let Some(table) = Node::find(doc, &fixture(ids.len())).and_then(Node::into_table) {
        let id = match table.get("id") {
            None => Some(0),
            Some(id) => id.as_integer().and_then(|id| u32::try_from(id).ok()),
        };
        // Anything else is an error for somebody to fix first.
        let Some(id) = id else {
            return;
        };
        ids.push(id);
    }
    let before = ids.clone();
    fill_ids(&mut ids);
    for (i, id) in ids.iter().enumerate().filter(|(i, id)| before[*i] != **id) {
        set(doc, &fixture(i), "id", i64::from(*id));
    }
}

/// Copies fixture `i` under a new name, to the end of the list.
pub fn duplicate_fixture(doc: &mut DocumentMut, i: usize, name: &str) {
    duplicate(doc, &[], "fixtures", i, name);
}

pub fn duplicate_node(doc: &mut DocumentMut, i: usize, name: &str) {
    duplicate(doc, &[], "nodes", i, name);
}

/// As [`duplicate_fixture`], for a mode of the profile at `profile`.
pub fn duplicate_mode(doc: &mut DocumentMut, profile: &[At], i: usize, name: &str) {
    duplicate(doc, profile, "modes", i, name);
}

fn duplicate(doc: &mut DocumentMut, parent: &[At], key: &str, i: usize, name: &str) {
    let path = [parent, &[Key(key), Nth(i)]].concat();
    let Some(mut copy) = table(doc, &path) else {
        return;
    };
    copy.insert("name", toml_edit::value(name));
    append(doc, parent, key, copy);
}

fn push_to(array: &mut Array, mut value: Value) {
    let prefix = match array.iter().last() {
        None => "".into(),
        Some(_) if array.len() == 1 => " ".into(),
        Some(last) => last.decor().prefix().cloned().unwrap_or_default(),
    };
    value.decor_mut().set_prefix(prefix);
    array.push_formatted(value);
}

/// `replace` keeps the layout of each place, so only the content moves.
fn swap_in(array: &mut Array, a: usize, b: usize) {
    if let (Some(first), Some(second)) = (array.get(a).cloned(), array.get(b).cloned()) {
        array.replace(a, second);
        array.replace(b, first);
    }
}

/// Sets which ports a node has, or `None` for every universe.
pub fn set_ports(doc: &mut DocumentMut, n: usize, ports: Option<&[Port]>) {
    let Some(ports) = ports else {
        return unset(doc, &node(n), "ports");
    };
    let value = |port: &Port| {
        let universe = Value::from(i64::from(port.universe));
        match port.sent_as {
            None => universe,
            Some(sent_as) => {
                let sent_as = Value::from(i64::from(sent_as));
                inline([("universe", universe), ("sent_as", sent_as)])
            }
        }
    };
    // Written as `[[nodes.ports]]`, they would have to become a plain list.
    let is_list = Node::find(doc, &[&node(n)[..], &[Key("ports")]].concat())
        .is_some_and(|ports| ports.into_array().is_some());
    if !is_list {
        unset(doc, &node(n), "ports");
    }
    let Some(list) = list(doc, &node(n), "ports") else {
        return;
    };
    while list.len() > ports.len() {
        list.remove(list.len() - 1);
    }
    for (i, port) in ports.iter().enumerate() {
        let new = value(port);
        match list.get(i) {
            None => push_to(list, new),
            // Leaves the layout of the others as it was.
            Some(old) if old.to_string().trim() == new.to_string().trim() => {}
            Some(_) => {
                list.replace(i, new);
            }
        }
    }
}

pub fn add_source(doc: &mut DocumentMut, name: &str, kind: &str) {
    let sources = doc.entry("sources").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    match sources {
        Item::Table(sources) => {
            let mut table = Table::from_iter([("type", Value::from(kind))]);
            table.decor_mut().set_prefix("\n");
            sources.insert(name, Item::Table(table));
        }
        other => {
            if let Some(sources) = other.as_table_like_mut() {
                sources.insert(name, Item::Value(inline([("type", kind.into())])));
            }
        }
    }
}

pub fn copy_source(doc: &mut DocumentMut, name: &str, copy: &str) {
    let Some(mut table) = table(doc, &source(name)) else {
        return;
    };
    let Some(sources) = Node::find(doc, &[Key("sources")]).and_then(Node::into_table) else {
        return;
    };
    let item = match sources.get(name) {
        Some(Item::Table(_)) => {
            table.decor_mut().set_prefix("\n");
            Item::Table(table)
        }
        _ => Item::Value(Value::InlineTable(table.into_inline_table())),
    };
    sources.insert(copy, item);
}

/// Renames a key, keeping what it holds.
pub fn rename_key(doc: &mut DocumentMut, path: &[At], old: &str, new: &str) {
    if let Some(table) = Node::find(doc, path).and_then(Node::into_table)
        && let Some(item) = table.remove(old)
    {
        table.insert(new, item);
    }
}

/// A profile written in the project, as the text of a file of its own.
pub fn extract_profile(doc: &mut DocumentMut, name: &str) -> Option<String> {
    let profile = Node::find(doc, &[Key("profiles"), Key(name)])?.into_table()?;
    let mut copy = DocumentMut::new();
    for (key, item) in profile.iter() {
        copy.insert(key, item.clone());
    }
    Some(copy.to_string())
}

/// The list called `key` in the table at `path`, created if need be.
fn list<'a>(doc: &'a mut DocumentMut, path: &[At], key: &str) -> Option<&'a mut Array> {
    let table = Node::find(doc, path)?.into_table()?;
    if !table.contains_key(key) {
        table.insert(key, Item::Value(Array::new().into()));
    }
    table.get_mut(key)?.as_array_mut()
}

/// Adds to the end of a list of values, matching the layout of the rest.
pub fn push(doc: &mut DocumentMut, path: &[At], key: &str, value: impl Into<Value>) {
    if let Some(array) = list(doc, path, key) {
        push_to(array, value.into());
    }
}

/// As [`push`], but in front of item `i`.
pub fn insert(doc: &mut DocumentMut, path: &[At], key: &str, i: usize, value: impl Into<Value>) {
    let Some(array) = list(doc, path, key) else {
        return;
    };
    let mut value = value.into();
    let Some(next) = array.get(i) else {
        return push_to(array, value);
    };
    value.decor_mut().set_prefix(match i {
        // What was first now needs a space, unless each has its own line.
        0 if array.len() == 1 => "".into(),
        _ => next.decor().prefix().cloned().unwrap_or_default(),
    });
    array.insert_formatted(i, value);
    if i == 0
        && let Some(second) = array.get_mut(1)
        && second
            .decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .is_empty()
    {
        second.decor_mut().set_prefix(" ");
    }
}

pub fn replace(doc: &mut DocumentMut, path: &[At], key: &str, i: usize, value: impl Into<Value>) {
    if let Some(array) = list(doc, path, key).filter(|array| i < array.len()) {
        array.replace(i, value);
    }
}

pub fn swap(doc: &mut DocumentMut, path: &[At], key: &str, a: usize, b: usize) {
    if let Some(array) = list(doc, path, key) {
        swap_in(array, a, b);
    }
}
