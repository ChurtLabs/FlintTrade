//! Pine's arrays and the script's own types.
//!
//! An array becomes a list of the file, and an array of an own type one list
//! for each field that orders depend on. An object becomes one value for each
//! such field. Pine hands objects and arrays on by reference, so an object
//! read from a list is the list and its place there until the list's order
//! changes, and one that would have two places of its own is refused.

use std::collections::HashMap;

use flinttrade_strategy::file::{Action, Change, Expr, Item, List, Remembered, Step};
use flinttrade_strategy::words::Kind;
use pinewasm_syntax::ast::{
    AnnotatedType, BinaryOp, CallArg, Expr as Pine, FieldTypeKind, ForInStmt, Ident, Stmt, TypeDecl,
};

use super::value::{self, Val, call, name, num, sub};
use super::{Block, Bound, Place, Read, Reader, live, loops};

pub const NO_MAPS: &str = "it uses maps or matrices, which FlintTrade's strategies can't hold yet";
const TWO_NAMES: &str =
    "it keeps one object in two places and changes it, and FlintTrade would change only one";
pub const GONE: &str = "it uses an object again after it went into a list, or after the list it came from changed its order";
const SOMETIMES: &str = "it changes a list in a part of a value Pine does not always work out";
const UNKNOWN_NA: &str = "it asks whether an object is there where FlintTrade does not keep that";

/// An array of the script.
#[derive(Debug, Clone, PartialEq)]
pub struct ListOf {
    /// The own type it holds.
    own: Option<String>,
    /// Its lists in the file, by field. A plain one has one, with no field.
    parts: Vec<(String, String)>,
}

impl ListOf {
    fn first(&self) -> Expr {
        name(&self.parts[0].1)
    }

    pub fn size(&self) -> Expr {
        call("list_size", [self.first()])
    }

    fn is(&self, other: &Self) -> bool {
        self.parts[0].1 == other.parts[0].1
    }
}

/// Where an object's values are.
#[derive(Debug, Clone, PartialEq)]
enum Home {
    /// Nowhere yet: it was just made.
    Loose,
    /// In values of the file, which last from candle to candle or not.
    Named(bool),
    /// In a list, at a place.
    At(ListOf, Expr),
}

/// An object of an own type.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    own: String,
    fields: Vec<(String, Val)>,
    /// Whether it is there and not `na`; nothing when that is not kept.
    there: Option<Expr>,
    home: Home,
}

impl Object {
    /// Whether both are the same object, not two alike.
    fn is(&self, other: &Self) -> bool {
        self.home != Home::Loose && self == other
    }

    /// A field by its path from the object.
    fn leaf(&self, path: &str) -> Option<&Val> {
        let (field, rest) = path
            .split_once('.')
            .map_or((path, None), |(f, r)| (f, Some(r)));
        let (_, value) = self.fields.iter().find(|(known, _)| known == field)?;
        match (rest, value) {
            (None, value) => Some(value),
            (Some(rest), Val::Object(inner)) => inner.leaf(rest),
            _ => None,
        }
    }

    /// Every plain value in it.
    fn each(&mut self, path: &str, see: &mut dyn FnMut(&str, &mut Expr)) {
        for (field, value) in &mut self.fields {
            let path = if path.is_empty() {
                field.clone()
            } else {
                format!("{path}.{field}")
            };
            match value {
                Val::Expr(expr) => see(&path, expr),
                Val::Object(inner) => inner.each(&path, see),
                _ => {}
            }
        }
    }
}

fn change(list: &str, how: Change) -> Action {
    Action::Change {
        list: list.to_owned(),
        how,
    }
}

/// The lists an expression reads.
pub fn lists_read(expr: &Expr, found: &mut Vec<String>) {
    value::each(expr, &mut |part| {
        if let Expr::Call { name, inputs } = part
            && name.starts_with("list_")
            && let Some(Expr::Name(list)) = inputs.first()
        {
            found.push(list.clone());
        }
    });
}

fn reads_list(expr: &Expr) -> bool {
    let mut found = Vec::new();
    lists_read(expr, &mut found);
    !found.is_empty()
}

const fn item(kind: Kind) -> Item {
    match kind {
        Kind::Truth => Item::YesNo,
        Kind::Text => Item::Word,
        Kind::Clock => Item::Time,
        Kind::Number | Kind::Unknown => Item::Number,
    }
}

impl<'a> Reader<'a> {
    /// What a field holds; nothing when no order can depend on it.
    fn field_kind(&self, of: &FieldTypeKind, field: &str) -> Option<Kind> {
        if !self.live.fields.contains(field) {
            return None;
        }
        match of {
            FieldTypeKind::Scalar(AnnotatedType::Int | AnnotatedType::Float) => Some(Kind::Number),
            FieldTypeKind::Scalar(AnnotatedType::Bool) => Some(Kind::Truth),
            FieldTypeKind::Scalar(AnnotatedType::String) => Some(Kind::Text),
            FieldTypeKind::Named(name) if self.enums.contains_key(name) => Some(Kind::Text),
            _ => None,
        }
    }

    fn own_type(&self, name: &str) -> Read<&'a TypeDecl> {
        let found = self.types.get(name).copied();
        found.ok_or_else(|| format!("nothing called {name} is known"))
    }

    /// An object of a type, with each of its plain values from `make`.
    fn shape(
        &self,
        own: &str,
        path: &str,
        home: &Home,
        make: &mut dyn FnMut(&str, Kind) -> Expr,
    ) -> Read<Object> {
        if path.split('.').count() > 8 {
            return Err(format!("its type {own} holds itself"));
        }
        let mut fields = Vec::new();
        for field in &self.own_type(own)?.fields {
            let named = &field.name.name;
            let path = if path.is_empty() {
                named.clone()
            } else {
                format!("{path}.{named}")
            };
            let value = match &field.ty.kind {
                FieldTypeKind::Named(inner) if self.types.contains_key(inner) => {
                    Val::Object(self.shape(inner, &path, home, make)?)
                }
                kind => match self.field_kind(kind, named) {
                    Some(kind) => make(&path, kind).into(),
                    None => Val::Style,
                },
            };
            fields.push((named.clone(), value));
        }
        Ok(Object {
            own: own.to_owned(),
            fields,
            there: None,
            home: home.clone(),
        })
    }

    /// Whether the script changes a field of this type anywhere.
    fn is_changed(&self, own: &str) -> bool {
        let Some(own) = self.types.get(own) else {
            return true;
        };
        own.fields.iter().any(|field| {
            let named = &field.name.name;
            let changed = self.reassigned.iter().any(|target| {
                target
                    .rsplit_once('.')
                    .is_some_and(|(_, last)| last == named)
            });
            changed
                || matches!(&field.ty.kind, FieldTypeKind::Named(inner)
                    if *inner != own.name.name && self.types.contains_key(inner) && self.is_changed(inner))
        })
    }

    /// `Type.new(...)`.
    pub fn make_object(&mut self, own: &str, args: &[CallArg]) -> Read<Val> {
        let declared = self.own_type(own)?;
        let mut given: Vec<Option<&Pine>> = vec![None; declared.fields.len()];
        for (index, arg) in args.iter().enumerate() {
            let at = match &arg.name {
                Some(name) => {
                    let mut fields = declared.fields.iter();
                    fields.position(|field| field.name.name == name.name)
                }
                None => Some(index),
            };
            let slot = at.and_then(|at| given.get_mut(at));
            *slot.ok_or_else(|| format!("{own} is given something it has no field for"))? =
                Some(&arg.value);
        }
        let wanted = self.list_name.take();
        let mut fields = Vec::new();
        for (field, given) in declared.fields.iter().zip(given) {
            let named = &field.name.name;
            self.list_name = Some(match &wanted {
                Some(wanted) => format!("{wanted}_{named}"),
                None => named.clone(),
            });
            let given = given.or(field.default.as_ref());
            let value = match &field.ty.kind {
                FieldTypeKind::Named(inner) if self.types.contains_key(inner) => {
                    let value = given.map(|given| self.value(given)).transpose()?;
                    match value {
                        None | Some(Val::Expr(Expr::Missing)) => Val::Object(self.absent(inner)?),
                        Some(value) => Val::Object(self.take_over(value, inner)?),
                    }
                }
                FieldTypeKind::Array(_) if self.live.fields.contains(named) => match given {
                    Some(given) => self.value(given)?,
                    None => return Err("a list of its own type starts as nothing".to_owned()),
                },
                kind => match (self.field_kind(kind, named), given) {
                    (Some(_), Some(given)) => self.number(given)?.into(),
                    (Some(_), None) => Expr::Missing.into(),
                    (None, Some(given)) => {
                        self.only_changes(given)?;
                        Val::Style
                    }
                    (None, None) => Val::Style,
                },
            };
            fields.push((named.clone(), value));
        }
        Ok(Val::Object(Object {
            own: own.to_owned(),
            fields,
            there: Some(Expr::Truth(true)),
            home: Home::Loose,
        }))
    }

    /// An object that is `na`.
    fn absent(&self, own: &str) -> Read<Object> {
        let mut object = self.shape(own, "", &Home::Loose, &mut |_, _| Expr::Missing)?;
        object.there = Some(Expr::Truth(false));
        Ok(object)
    }

    /// Reads a part that only matters for the lists it changes.
    pub fn only_changes(&mut self, expr: &Pine) -> Read<()> {
        let mut parts = Vec::new();
        let live = &self.live;
        live::visit(expr, &mut |part| {
            let changes = live.is_live_change(part);
            if changes {
                parts.push(part);
            }
            !changes
        });
        // One inside a question runs only when its answer is reached.
        let mut asked = 0;
        live::visit(expr, &mut |part| match part {
            Pine::Ternary { then_e, else_e, .. } => {
                for way in [then_e, else_e] {
                    live::visit(way, &mut |part| {
                        asked += usize::from(live.is_live_change(part));
                        true
                    });
                }
                true
            }
            Pine::If(_) | Pine::Switch(_) | Pine::Loop(_) => {
                asked += 1;
                false
            }
            Pine::Binary {
                op: BinaryOp::And | BinaryOp::Or,
                rhs,
                ..
            } => {
                live::visit(rhs, &mut |part| {
                    asked += usize::from(live.is_live_change(part));
                    true
                });
                true
            }
            _ => true,
        });
        if asked > 0 && !parts.is_empty() {
            return Err(SOMETIMES.to_owned());
        }
        for part in parts {
            match part {
                Pine::Call {
                    callee,
                    args,
                    type_args,
                    ..
                } => self.any_call(callee, args, type_args, false)?,
                Pine::MethodCall {
                    receiver,
                    method,
                    args,
                    ..
                } => self.method_call(receiver, &method.name, args, false)?,
                part => self.value(part)?,
            };
        }
        Ok(())
    }

    /// An object to be kept somewhere new, where Pine keeps the same one.
    fn take_over(&mut self, value: Val, own: &str) -> Read<Object> {
        let mut object = match value {
            Val::Object(object) if object.own == own => object,
            _ => return Err(format!("it needs an object of its type {own}")),
        };
        if object.home != Home::Loose && self.is_changed(own) {
            if object.home != Home::Named(false) {
                return Err(TWO_NAMES.to_owned());
            }
            // One made on this candle goes there whole, and its name is done.
            let inside = self.loops.last().copied().unwrap_or(0);
            for (index, scope) in self.scopes.iter_mut().enumerate() {
                for bound in scope.values_mut() {
                    if matches!(bound, Bound::Value(Val::Object(known)) if known.is(&object)) {
                        if index < inside {
                            return Err(TWO_NAMES.to_owned());
                        }
                        *bound = Bound::Gone;
                    }
                }
            }
        }
        object.settle(&Home::Loose);
        Ok(object)
    }

    /// A field of a value.
    pub fn field(&mut self, of: Val, field: &str) -> Read<Val> {
        match of {
            Val::Object(object) => {
                let mut fields = object.fields.into_iter();
                let found = fields.find(|(known, _)| known == field);
                let (_, value) =
                    found.ok_or_else(|| format!("its type {} has no {field}", object.own))?;
                self.saw(&value);
                Ok(value)
            }
            Val::Style => Ok(Val::Style),
            _ => Err(format!("it reads {field} of something that has no fields")),
        }
    }

    /// The value a dotted name stands for, when its first word is a name of
    /// the script.
    pub fn path(&mut self, word: &str) -> Option<Read<Val>> {
        let (head, rest) = word.split_once('.')?;
        let mut value = match self.look_up(head)? {
            Bound::Value(value) => value.clone(),
            Bound::Changing(_) => return Some(Err(NO_MAPS.to_owned())),
            Bound::Lost => return Some(Err(super::steps::lost(head))),
            Bound::Gone => return Some(Err(GONE.to_owned())),
        };
        for field in rest.split('.') {
            match self.field(value, field) {
                Ok(inner) => value = inner,
                Err(reason) => return Some(Err(reason)),
            }
        }
        Some(Ok(value))
    }

    /// Notes what a value reads, so that nothing later in its statement may
    /// change it: changes run first.
    fn saw(&mut self, value: &Val) {
        if let Val::Expr(expr) = value {
            value::each(expr, &mut |part| {
                if let Expr::Name(name) = part {
                    self.reads.insert(name.clone());
                }
            });
        }
    }

    /// Checks that nothing read what a step is about to change.
    fn touch(&self, name: &str, is_value: bool) -> Read<()> {
        if self.pending.contains(name) || (is_value && self.reads.contains(name)) {
            return Err("it reads something and changes it in one value".to_owned());
        }
        Ok(())
    }

    /// Adds a step that runs before the statement being read.
    fn first(&mut self, action: Action) -> Read<()> {
        if self.conditions > self.standing || self.ways > 0 {
            return Err(SOMETIMES.to_owned());
        }
        self.before.push(self.line, action);
        Ok(())
    }

    /// Gives a value its own name from here on.
    pub fn hold_expr(&mut self, wanted: &str, value: Expr) -> Read<Expr> {
        let kind = self.kind(&value);
        let target = self.fresh(wanted);
        self.remember_name(&target, kind, Place::Rules);
        self.first(Action::Set {
            name: target.clone(),
            value,
        })?;
        Ok(Expr::Name(target))
    }

    /// Whether a name can hold something else later on this candle.
    pub fn can_change(&self, expr: &Expr) -> bool {
        let mut found = reads_list(expr);
        value::each(expr, &mut |part| {
            if let Expr::Name(name) = part {
                found |= self.slots.contains(name);
                let bounds = self.scopes.iter().flat_map(HashMap::values);
                for bound in bounds {
                    found |= matches!(bound, Bound::Changing(known) if known == name);
                }
            }
        });
        found
    }

    /// A value that stays what it is now while lists and names change.
    pub fn hold(&mut self, value: Val, wanted: &str) -> Read<Val> {
        match value {
            Val::Expr(expr) if self.can_change(&expr) => Ok(self.hold_expr(wanted, expr)?.into()),
            Val::Object(mut object) => {
                match object.home.clone() {
                    Home::Loose => {
                        let mut leaves = Vec::new();
                        object.each("", &mut |path, expr| {
                            leaves.push((path.to_owned(), expr.clone()));
                        });
                        let all = self.is_changed(&object.own);
                        let mut held = HashMap::new();
                        for (path, expr) in leaves {
                            if all || !(self.is_fixed(&expr) || matches!(expr, Expr::Number(_))) {
                                let wanted = format!("{wanted}_{path}");
                                let expr = self.hold_expr(&wanted, expr)?;
                                held.insert(path, expr);
                            }
                        }
                        object.each("", &mut |path, expr| {
                            if let Some(held) = held.remove(path) {
                                *expr = held;
                            }
                        });
                        object.settle(&Home::Named(false));
                    }
                    // Nothing changes its fields, so a copy is as good.
                    Home::At(..) if !self.is_changed(&object.own) => {
                        object.settle(&Home::Loose);
                        return self.hold(Val::Object(object), wanted);
                    }
                    Home::At(list, at) if self.can_change(&at) => {
                        let at = self.hold_expr(&format!("{wanted}_at"), at)?;
                        object = self.at(&list, at)?;
                    }
                    _ => {}
                }
                Ok(Val::Object(object))
            }
            value => Ok(value),
        }
    }

    /// A value whose earlier candles can be read, which a list's can't.
    pub fn settle(&mut self, value: Expr) -> Read<Expr> {
        if reads_list(&value) {
            self.hold_expr("value", value)
        } else {
            Ok(value)
        }
    }

    /// A value, or an object that is `na` when its name is said to hold one.
    pub fn typed(&mut self, given: &Pine, own: Option<&String>) -> Read<Val> {
        if let (Pine::Na { .. }, Some(own)) = (given, own)
            && self.types.contains_key(own)
        {
            return self.absent(own).map(Val::Object);
        }
        let is_drawn = own.is_some_and(|own| {
            matches!(
                own.as_str(),
                "line" | "label" | "box" | "table" | "linefill" | "polyline"
            )
        });
        if is_drawn && matches!(given, Pine::Na { .. }) {
            return Ok(Val::Style);
        }
        self.value(given)
    }

    /// The object at a place of a list.
    fn at(&mut self, list: &ListOf, at: Expr) -> Read<Object> {
        let own = list.own.as_deref().unwrap_or_default();
        let home = Home::At(list.clone(), at.clone());
        let mut object = self.shape(own, "", &home, &mut |path, _| {
            let part = list.parts.iter().find(|(known, _)| known == path);
            part.map_or(Expr::Missing, |(_, list)| {
                call("list_item", [name(list), at.clone()])
            })
        })?;
        object.there = Some(Expr::Truth(true));
        Ok(object)
    }

    /// Adds a list to the file, or one for each field of an own type.
    fn new_list(&mut self, own: Option<&str>, kind: Kind) -> Read<ListOf> {
        let wanted = self.list_name.take().unwrap_or_else(|| "list".to_owned());
        let mut leaves = Vec::new();
        if let Some(own) = own {
            self.shape(own, "", &Home::Loose, &mut |path, kind| {
                leaves.push((path.to_owned(), kind));
                Expr::Missing
            })?;
            if self.has_list_field(own) {
                return Err("its list holds objects that hold lists".to_owned());
            }
            if leaves.is_empty() {
                leaves.push((String::new(), Kind::Truth));
            }
        } else {
            leaves.push((String::new(), kind));
        }
        let mut parts = Vec::new();
        for (path, kind) in leaves {
            let wanted = if path.is_empty() {
                wanted.clone()
            } else {
                format!("{wanted}_{path}")
            };
            let named = self.fresh(&wanted);
            self.remember_name(&named, kind, Place::Rules);
            self.file.lists.push(List {
                name: named.clone(),
                comment: None,
                of: item(kind),
            });
            parts.push((path, named));
        }
        Ok(ListOf {
            own: own.map(str::to_owned),
            parts,
        })
    }

    fn has_list_field(&self, own: &str) -> bool {
        let Some(own) = self.types.get(own) else {
            return false;
        };
        own.fields.iter().any(|field| match &field.ty.kind {
            FieldTypeKind::Array(_) => self.live.fields.contains(&field.name.name),
            FieldTypeKind::Named(inner) => *inner != own.name.name && self.has_list_field(inner),
            _ => false,
        })
    }

    /// Whether a list was made by the statement being read.
    fn is_new(&self, list: &ListOf) -> bool {
        let at = self.file.lists.iter();
        at.skip(self.lists_before)
            .any(|known| known.name == list.parts[0].1)
    }

    /// `array.new<type>(size, value)` and its older spellings.
    pub fn new_array(&mut self, word: &str, types: &[Ident], args: &[CallArg]) -> Read<Val> {
        let of = match (word.strip_prefix("array.new_"), types.first()) {
            (Some(of), _) => of,
            (None, Some(of)) => &of.name,
            (None, None) => return Err("it does not say what its list holds".to_owned()),
        };
        let (own, kind) = match of {
            "float" | "int" => (None, Kind::Number),
            "bool" => (None, Kind::Truth),
            "string" => (None, Kind::Text),
            of if self.types.contains_key(of) => (Some(of), Kind::Unknown),
            of if self.enums.contains_key(of) => (None, Kind::Text),
            _ => return Ok(Val::Style),
        };
        let given = super::calls::by_name(word, args, &["size", "initial_value"])?;
        let times = given[0].1.map(|size| self.number(size)).transpose()?;
        let times = times.filter(|times| *times != num(0.0));
        let fill = given[1].1.map(|value| self.number(value)).transpose()?;
        let list = self.new_list(own, kind)?;
        let Some(times) = times else {
            for (_, part) in list.parts.clone() {
                self.first(change(&part, Change::Clear))?;
            }
            return Ok(Val::List(list));
        };
        if own.is_some() {
            return Err("its list of an own type starts with empty places".to_owned());
        }
        let value = match fill {
            None if kind == Kind::Truth => Expr::Truth(false),
            value => value.unwrap_or(Expr::Missing),
        };
        let part = list.parts[0].1.clone();
        self.first(change(&part, Change::Fill { times, value }))?;
        Ok(Val::List(list))
    }

    /// `array.from(...)`.
    fn array_from(&mut self, args: &[CallArg]) -> Read<Val> {
        let wanted = self.list_name.take();
        let mut values = Vec::new();
        for arg in args {
            values.push(self.value(&arg.value)?);
        }
        if matches!(values.first(), Some(Val::Style)) {
            return Ok(Val::Style);
        }
        let own = match values.first() {
            Some(Val::Object(object)) => Some(object.own.clone()),
            _ => None,
        };
        let mut kinds = values.iter().map(|value| match value {
            Val::Expr(expr) => self.kind(expr),
            _ => Kind::Unknown,
        });
        let kind = kinds.find(|kind| *kind != Kind::Unknown);
        let kind = kind.unwrap_or(Kind::Number);
        self.list_name = wanted;
        let list = self.new_list(own.as_deref(), kind)?;
        for (_, part) in list.parts.clone() {
            self.first(change(&part, Change::Clear))?;
        }
        for value in values {
            self.store(&list, value, &Change::Add)?;
        }
        Ok(Val::List(list))
    }

    /// Puts a value, or each field of an object, into a list.
    fn store(&mut self, list: &ListOf, value: Val, how: &dyn Fn(Expr) -> Change) -> Read<()> {
        let Some(own) = &list.own else {
            let value = self.expr(value)?;
            return self.first(change(&list.parts[0].1, how(value)));
        };
        let object = self.take_over(value, own)?;
        if object.there != Some(Expr::Truth(true)) {
            return Err("it may put na into a list of its own type".to_owned());
        }
        let mut values = Vec::new();
        for (path, part) in &list.parts {
            let value = match object.leaf(path) {
                Some(Val::Expr(expr)) => expr.clone(),
                _ if path.is_empty() => Expr::Truth(true),
                _ => Expr::Missing,
            };
            // What it reads from a list must be read before any part changes.
            let value = if list.parts.len() > 1 && reads_list(&value) {
                self.hold_expr(&format!("new_{path}"), value)?
            } else {
                value
            };
            values.push((part.clone(), value));
        }
        for (part, value) in values {
            self.first(change(&part, how(value)))?;
        }
        Ok(())
    }

    /// Checks a change of a list's order, and drops the objects it moves.
    fn reorder(&mut self, list: &ListOf, is_value: bool) -> Read<()> {
        for (_, part) in &list.parts {
            self.touch(part, is_value)?;
        }
        if self.walked.iter().any(|walked| walked.is(list)) && !self.leaves_next {
            return Err("it changes a list while going through it".to_owned());
        }
        for bound in self.scopes.iter_mut().flat_map(HashMap::values_mut) {
            if let Bound::Value(Val::Object(Object {
                home: Home::At(from, _),
                ..
            })) = bound
                && from.is(list)
            {
                *bound = Bound::Gone;
            }
        }
        Ok(())
    }

    /// A call of `array.`, with its list as the first input.
    pub fn array_call(&mut self, word: &str, args: &[CallArg], is_value: bool) -> Read<Val> {
        let method = word.strip_prefix("array.").unwrap_or(word);
        if method == "from" {
            return self.array_from(args);
        }
        let Some((list, rest)) = args.split_first() else {
            return Err(format!("{word} is missing its list"));
        };
        let list = self.value(&list.value)?;
        self.list_method(list, method, rest, is_value)
    }

    /// Something a list does, or a drawing that is kept in place of one.
    #[allow(clippy::too_many_lines)] // one arm for each of Pine's words
    pub fn list_method(
        &mut self,
        list: Val,
        method: &str,
        args: &[CallArg],
        is_value: bool,
    ) -> Read<Val> {
        let list = match list {
            Val::List(list) => list,
            Val::Style => {
                for arg in args {
                    self.only_changes(&arg.value)?;
                }
                return Ok(Val::Style);
            }
            _ => {
                return Err(format!(
                    "it asks for {method} of something that is not a list"
                ));
            }
        };
        let word = format!("array.{method}");
        let first = list.first();
        if !matches!(method, "size" | "get" | "first" | "last" | "copy" | "slice") {
            for (_, part) in &list.parts {
                self.touch(part, false)?;
            }
        }
        let needs_plain = !matches!(
            method,
            "size"
                | "get"
                | "first"
                | "last"
                | "copy"
                | "slice"
                | "push"
                | "unshift"
                | "insert"
                | "set"
                | "remove"
                | "pop"
                | "shift"
                | "clear"
                | "reverse"
        );
        if needs_plain && list.own.is_some() {
            return Err(format!("it asks for {method} of a list of its own type"));
        }
        let given = |inputs: &[&'static str]| super::calls::by_name(&word, args, inputs);
        let whole = |of: &str| -> Read<Val> { Ok(call(of, [first.clone()]).into()) };
        match method {
            "size" => Ok(list.size().into()),
            "get" | "first" | "last" => {
                let at = match method {
                    "first" => num(0.0),
                    "last" if list.own.is_some() => sub(list.size(), num(1.0)),
                    "last" => value::negative(-1.0),
                    _ => {
                        let at = given(&["index"])?[0].1.ok_or("it is missing its index")?;
                        self.number(at)?
                    }
                };
                if list.own.is_some() {
                    // Counted from the start, so it stays when one is added.
                    let at = match at {
                        Expr::Minus(back) => sub(list.size(), *back),
                        at => at,
                    };
                    return Ok(Val::Object(self.at(&list, at)?));
                }
                let value = call("list_item", [first, at]).into();
                self.saw(&value);
                Ok(value)
            }
            "includes" | "indexof" => {
                let of = given(&["value"])?[0].1.ok_or("it is missing its value")?;
                let of = self.number(of)?;
                let found = call("list_find", [first, of]);
                Ok(if method == "includes" {
                    value::not(call("is_missing", [found])).into()
                } else {
                    call("or_else", [found, value::negative(-1.0)]).into()
                })
            }
            "every" | "some" => {
                let found = call("list_find", [first, Expr::Truth(method == "some")]);
                let none = call("is_missing", [found]);
                Ok(if method == "every" {
                    none
                } else {
                    value::not(none)
                }
                .into())
            }
            "max" | "min" => {
                if let Some(nth) = given(&["nth"])?[0].1
                    && self.number(nth)? != num(0.0)
                {
                    return Err(format!("it asks for a further {method} of a list"));
                }
                whole(if method == "max" {
                    "list_highest"
                } else {
                    "list_lowest"
                })
            }
            "sum" => whole("list_total"),
            "avg" => whole("list_average"),
            "range" => Ok(sub(
                call("list_highest", [first.clone()]),
                call("list_lowest", [first]),
            )
            .into()),
            "median" => Ok(call("list_percentile", [first, num(50.0)]).into()),
            "percentile_linear_interpolation" => {
                let percent = given(&["percentage"])?[0]
                    .1
                    .ok_or("it is missing its percent")?;
                let percent = self.number(percent)?;
                Ok(call("list_percentile", [first, percent]).into())
            }
            "stdev" | "variance" => {
                let biased = given(&["biased"])?[0].1;
                let biased = biased.map(|biased| self.number(biased)).transpose()?;
                let spread = call("list_deviation", [first]);
                let square = call("power", [spread.clone(), num(2.0)]);
                let more = value::div(list.size(), sub(list.size(), num(1.0)));
                Ok(match (method, biased) {
                    ("stdev", None | Some(Expr::Truth(true))) => spread,
                    ("stdev", Some(Expr::Truth(false))) => value::mul(spread, call("sqrt", [more])),
                    (_, None | Some(Expr::Truth(true))) => square,
                    (_, Some(Expr::Truth(false))) => value::mul(square, more),
                    _ => return Err(format!("{word} is asked for in a way that changes")),
                }
                .into())
            }
            "copy" | "slice" => {
                let (from, to) = if method == "copy" {
                    (num(0.0), None)
                } else {
                    let given = given(&["index_from", "index_to"])?;
                    let from = given[0].1.ok_or("it is missing its first index")?;
                    let to = given[1].1.ok_or("it is missing its last index")?;
                    self.note("a slice is a list of its own here, so a change to one is not seen in the other");
                    (self.number(from)?, Some(self.number(to)?))
                };
                if list.own.as_deref().is_some_and(|own| self.is_changed(own)) {
                    return Err(TWO_NAMES.to_owned());
                }
                let kind = self.kind(&first);
                let made = self.new_list(list.own.as_deref(), kind)?;
                for ((_, part), (_, of)) in made.parts.clone().iter().zip(&list.parts) {
                    let how = Change::Copy {
                        of: of.clone(),
                        from: from.clone(),
                        to: to.clone(),
                    };
                    self.first(change(part, how))?;
                }
                Ok(Val::List(made))
            }
            "concat" => {
                let other = given(&["id2"])?[0]
                    .1
                    .ok_or("it is missing its other list")?;
                let Val::List(other) = self.value(other)? else {
                    return Err("it joins a list with something else".to_owned());
                };
                let turn = self.fresh("turn");
                self.remember_name(&turn, Kind::Number, Place::Rules);
                let next = call("list_item", [other.first(), name(&turn)]);
                let add = change(&list.parts[0].1, Change::Add(next));
                self.first(Action::Repeat {
                    counter: turn,
                    from: num(0.0),
                    to: other.size(),
                    body: vec![add.into()],
                })?;
                Ok(Val::List(list))
            }
            "push" | "unshift" => {
                let value = given(&["value"])?[0].1.ok_or("it is missing its value")?;
                let new = self.value(value)?;
                if method == "push" {
                    if self.walked.iter().any(|walked| walked.is(&list)) {
                        return Err("it changes a list while going through it".to_owned());
                    }
                    self.store(&list, new, &Change::Add)?;
                } else {
                    self.reorder(&list, false)?;
                    let how = |value| Change::Insert {
                        at: num(0.0),
                        value,
                    };
                    self.store(&list, new, &how)?;
                }
                Ok(Val::List(list))
            }
            "insert" | "set" => {
                let given = given(&["index", "value"])?;
                let at = given[0].1.ok_or("it is missing its index")?;
                let at = self.number(at)?;
                let value = given[1].1.ok_or("it is missing its value")?;
                let new = self.value(value)?;
                let at = if list.parts.len() > 1 && reads_list(&at) {
                    self.hold_expr("at", at)?
                } else {
                    at
                };
                let is_insert = method == "insert";
                // Putting an object back where it is changes nothing.
                if let Val::Object(object) = &new
                    && object.home == Home::At(list.clone(), at.clone())
                    && !is_insert
                {
                    return Ok(Val::List(list));
                }
                // What was at this place is an object of its own from now on.
                if is_insert || list.own.is_some() {
                    self.reorder(&list, false)?;
                }
                let how = |value| {
                    let at = at.clone();
                    if is_insert {
                        Change::Insert { at, value }
                    } else {
                        Change::Replace { at, value }
                    }
                };
                self.store(&list, new, &how)?;
                Ok(Val::List(list))
            }
            "remove" | "pop" | "shift" => {
                let at = match method {
                    "pop" => value::negative(-1.0),
                    "shift" => num(0.0),
                    _ => {
                        let at = given(&["index"])?[0].1.ok_or("it is missing its index")?;
                        self.number(at)?
                    }
                };
                let at = if (is_value || list.parts.len() > 1) && reads_list(&at) {
                    self.hold_expr("at", at)?
                } else {
                    at
                };
                self.reorder(&list, is_value)?;
                // What it takes out is read first.
                let taken = if !is_value {
                    Val::Style
                } else if list.own.is_some() {
                    let mut object = self.at(&list, at.clone())?;
                    object.settle(&Home::Loose);
                    self.hold(Val::Object(object), "taken")?
                } else {
                    let taken = call("list_item", [first, at.clone()]);
                    self.hold_expr("taken", taken)?.into()
                };
                for (_, part) in list.parts.clone() {
                    self.first(change(&part, Change::Remove(at.clone())))?;
                }
                Ok(taken)
            }
            "clear" | "reverse" | "sort" | "fill" => {
                self.reorder(&list, is_value)?;
                let how = match method {
                    "clear" => Change::Clear,
                    "reverse" => Change::Reverse,
                    "sort" => Change::Sort {
                        down: match given(&["order"])?[0].1 {
                            None => false,
                            Some(Pine::Ident(word)) if word.name == "order.ascending" => false,
                            Some(Pine::Ident(word)) if word.name == "order.descending" => true,
                            Some(_) => return Err("the order it sorts in changes".to_owned()),
                        },
                    },
                    _ => {
                        let given = given(&["value", "index_from", "index_to"])?;
                        if given[1].1.is_some() || given[2].1.is_some() {
                            return Err("it fills only a part of a list".to_owned());
                        }
                        let value = given[0].1.ok_or("it is missing its value")?;
                        Change::Fill {
                            times: list.size(),
                            value: self.number(value)?,
                        }
                    }
                };
                for (_, part) in list.parts.clone() {
                    self.first(change(&part, how.clone()))?;
                }
                Ok(Val::List(list))
            }
            _ => Err(format!("FlintTrade's lists have no {method}")),
        }
    }

    /// Gives a list or an object made by a plain `=` its name.
    pub fn bind_made(&mut self, named: &Ident, value: Val, given: Option<&Pine>) -> Read<()> {
        let changes = self.reassigned.contains(&named.name);
        // What another name holds may be replaced there later.
        let moves = changes
            || match given {
                Some(Pine::Ident(word)) => self.is_reassigned(&word.name),
                _ => true,
            };
        let value = match value {
            Val::Object(object) => {
                let is_alias = match &object.home {
                    Home::Loose => false,
                    Home::At(..) => changes,
                    Home::Named(_) => moves,
                };
                let own = object.own.clone();
                let object = if is_alias {
                    self.take_over(Val::Object(object), &own)?
                } else {
                    object
                };
                let Val::Object(mut object) = self.hold(Val::Object(object), &named.name)? else {
                    return Err(NO_MAPS.to_owned());
                };
                if changes {
                    // Each of its values must be one the rules can set again.
                    object.settle(&Home::Loose);
                    object = self.name_all(object, &named.name)?;
                }
                Val::Object(object)
            }
            Val::List(list) if moves && !self.is_new(&list) => {
                return Err("it gives one list two names".to_owned());
            }
            value => value,
        };
        self.put(&named.name, Bound::Value(value));
        Ok(())
    }

    /// Whether the script gives a name, or a field of any object by its name,
    /// another value.
    fn is_reassigned(&self, word: &str) -> bool {
        let last = |word: &str| word.rsplit_once('.').map(|(_, last)| last.to_owned());
        self.reassigned.contains(word)
            || last(word).is_some_and(|field| {
                let mut targets = self.reassigned.iter();
                targets.any(|target| last(target).as_ref() == Some(&field))
            })
    }

    /// Gives every value of an object a name the rules can set.
    fn name_all(&mut self, mut object: Object, wanted: &str) -> Read<Object> {
        let mut leaves = Vec::new();
        object.each("", &mut |path, expr| {
            leaves.push((path.to_owned(), expr.clone()))
        });
        let mut made = HashMap::new();
        for (path, expr) in leaves {
            let value = self.hold_expr(&format!("{wanted}_{path}"), expr)?;
            self.slot(&value);
            made.insert(path, value);
        }
        object.each("", &mut |path, expr| {
            if let Some(made) = made.remove(path) {
                *expr = made;
            }
        });
        self.keep_there(&mut object, wanted, &mut |reader, wanted, _, there| {
            let value = reader.hold_expr(wanted, there)?;
            reader.slot(&value);
            Ok(value)
        })?;
        object.settle(&Home::Named(false));
        Ok(object)
    }

    fn slot(&mut self, value: &Expr) {
        if let Expr::Name(name) = value {
            self.slots.insert(name.clone());
        }
    }

    /// A `var` that holds a list or an object. `made` is what made it, which
    /// runs once.
    pub fn remember_made(
        &mut self,
        named: &Ident,
        value: Val,
        mut made: Block,
        comment: Option<String>,
        out: &mut Block,
    ) -> Read<()> {
        // The lists it made are empty to begin with.
        let new = &self.file.lists[self.lists_before.min(self.file.lists.len())..];
        let clears = |step: &Step| {
            matches!(&step.action, Action::Change { list: of, how: Change::Clear }
                if new.iter().any(|list| list.name == *of))
        };
        while made.steps.first().is_some_and(clears) {
            made.steps.remove(0);
            made.origins.remove(0);
        }
        let value = match value {
            Val::List(list) => {
                if !self.is_new(&list) {
                    return Err("it keeps a list another name made".to_owned());
                }
                let index = self
                    .file
                    .lists
                    .iter()
                    .position(|l| l.name == list.parts[0].1);
                if let Some(index) = index {
                    self.file.lists[index].comment = comment;
                }
                Val::List(list)
            }
            Val::Object(mut object) => {
                if object.home != Home::Loose {
                    return Err(TWO_NAMES.to_owned());
                }
                let mut leaves = Vec::new();
                object.each("", &mut |path, expr| {
                    leaves.push((path.to_owned(), expr.clone()))
                });
                let kinds = self.leaf_kinds(&object.own)?;
                let mut kept = HashMap::new();
                let mut comment = comment;
                let mut keep = |reader: &mut Self, wanted: &str, kind, start: Expr| {
                    let target = reader.fresh(wanted);
                    reader.remember_name(&target, kind, Place::Rules);
                    let fixed = reader.is_fixed(&start) || start == Expr::Missing;
                    reader.file.remembered.push(Remembered {
                        name: target.clone(),
                        comment: comment.take(),
                        start: if fixed { start.clone() } else { Expr::Missing },
                    });
                    if !fixed {
                        let set = Action::Set {
                            name: target.clone(),
                            value: start,
                        };
                        made.push(reader.line, set);
                    }
                    reader.slots.insert(target.clone());
                    Ok(Expr::Name(target))
                };
                for (path, expr) in leaves {
                    let wanted = format!("{}_{path}", named.name);
                    let kind = kinds.get(&path).copied().unwrap_or(Kind::Unknown);
                    kept.insert(path, keep(self, &wanted, kind, expr)?);
                }
                object.each("", &mut |path, expr| {
                    if let Some(kept) = kept.remove(path) {
                        *expr = kept;
                    }
                });
                object.settle(&Home::Named(true));
                self.keep_there(&mut object, &named.name, &mut keep)?;
                Val::Object(object)
            }
            value => value,
        };
        if !made.steps.is_empty() {
            if self.conditions > 0 {
                return Err("a value kept from candle to candle starts inside a block".to_owned());
            }
            self.once(made, out);
        }
        self.put(&named.name, Bound::Value(value));
        Ok(())
    }

    /// Keeps whether an object and those inside it are there.
    fn keep_there(
        &mut self,
        object: &mut Object,
        wanted: &str,
        keep: &mut dyn FnMut(&mut Self, &str, Kind, Expr) -> Read<Expr>,
    ) -> Read<()> {
        self.keep_this_there(object, wanted, wanted, keep)
    }

    fn keep_this_there(
        &mut self,
        object: &mut Object,
        last: &str,
        wanted: &str,
        keep: &mut dyn FnMut(&mut Self, &str, Kind, Expr) -> Read<Expr>,
    ) -> Read<()> {
        object.there = match object.there.take() {
            Some(there) if self.live.asked.contains(last) => {
                let wanted = format!("{wanted}_is_there");
                Some(keep(self, &wanted, Kind::Truth, there)?)
            }
            _ => None,
        };
        for (field, value) in &mut object.fields {
            if let Val::Object(inner) = value {
                self.keep_this_there(inner, field, &format!("{wanted}_{field}"), keep)?;
            }
        }
        Ok(())
    }

    fn leaf_kinds(&self, own: &str) -> Read<HashMap<String, Kind>> {
        let mut kinds = HashMap::new();
        self.shape(own, "", &Home::Loose, &mut |path, kind| {
            kinds.insert(path.to_owned(), kind);
            Expr::Missing
        })?;
        Ok(kinds)
    }

    /// Runs steps on the first candle the rules run on, and never again.
    pub fn once(&mut self, block: Block, out: &mut Block) {
        let when = self.first_run();
        let nothing = Block::default();
        self.push_if(vec![(when, None, block)], nothing, out);
    }

    /// Whether the rules run for the first time. Not the same as the first
    /// candle: a run begins with past candles that only warm it up.
    pub fn first_run(&mut self) -> Expr {
        let known = self.started.clone();
        let started = known.unwrap_or_else(|| {
            let started = self.fresh("started");
            self.remember_name(&started, Kind::Truth, Place::Rules);
            self.file.remembered.push(Remembered {
                name: started.clone(),
                comment: None,
                start: Expr::Truth(false),
            });
            self.started = Some(started.clone());
            started
        });
        value::not(name(&started))
    }

    /// `:=` on a list, an object or one of its fields. Nothing when the name
    /// is none of these.
    pub fn change_made(&mut self, target: &str, given: &Pine) -> Option<Read<()>> {
        let (of, field) = match target.rsplit_once('.') {
            Some((of, field)) => (of, Some(field)),
            None => (target, None),
        };
        let known = match self.look_up(target) {
            Some(Bound::Value(value @ (Val::List(_) | Val::Object(_) | Val::Style))) => {
                Ok(value.clone())
            }
            Some(Bound::Gone) => Err(GONE.to_owned()),
            Some(_) => return None,
            None => self.path(target)?,
        };
        let known = match known {
            Ok(known) => known,
            Err(reason) => return Some(Err(reason)),
        };
        // A field with no home is a field of a value that is gone at once.
        let is_loose = field.is_some() && {
            let owner = match self.look_up(of) {
                Some(Bound::Value(value)) => Some(value.clone()),
                _ => self.path(of).and_then(Result::ok),
            };
            matches!(owner, Some(Val::Object(object)) if object.home == Home::Loose)
        };
        if is_loose {
            return Some(Err(
                "it changes an object FlintTrade does not keep".to_owned()
            ));
        }
        Some(self.replace_made(known, given))
    }

    fn replace_made(&mut self, known: Val, given: &Pine) -> Read<()> {
        match known {
            Val::Style => self.only_changes(given),
            Val::Expr(slot) => {
                let value = self.number(given)?;
                let set = self.write(&slot, value)?;
                self.first(set)
            }
            Val::List(list) => {
                let Val::List(new) = self.value(given)? else {
                    return Err("it turns a list into something else".to_owned());
                };
                if !self.is_new(&new) {
                    return Err("it gives one list two names".to_owned());
                }
                self.reorder(&list, false)?;
                for ((_, part), (_, of)) in list.parts.iter().zip(&new.parts) {
                    let how = Change::Copy {
                        of: of.clone(),
                        from: num(0.0),
                        to: None,
                    };
                    self.first(change(part, how))?;
                }
                Ok(())
            }
            Val::Object(object) => {
                if matches!(object.home, Home::At(..)) {
                    return Err("it gives the name of an object in a list to another".to_owned());
                }
                let new = match self.value(given)? {
                    Val::Expr(Expr::Missing) => self.absent(&object.own)?,
                    value => self.take_over(value, &object.own)?,
                };
                self.replace_object(object, new)
            }
            _ => Err("it changes a value that can't be changed".to_owned()),
        }
    }

    fn replace_object(&mut self, mut object: Object, mut new: Object) -> Read<()> {
        let (mut slots, mut values) = (Vec::new(), Vec::new());
        object.each("", &mut |_, expr| slots.push(expr.clone()));
        new.each("", &mut |_, expr| values.push(expr.clone()));
        pair_there(&object, &new, &mut slots, &mut values)?;
        // A value that reads what is set before it is read first.
        for index in 1..values.len() {
            let mut reads = false;
            value::each(&values[index], &mut |part| {
                reads |= slots[..index].contains(part)
            });
            if reads {
                let value = std::mem::replace(&mut values[index], Expr::Missing);
                values[index] = self.hold_expr("new", value)?;
            }
        }
        for (slot, value) in slots.iter().zip(values) {
            let set = self.write(slot, value)?;
            self.first(set)?;
        }
        Ok(())
    }

    /// The step that gives a kept value of an object another.
    fn write(&self, slot: &Expr, value: Expr) -> Read<Action> {
        if let Expr::Name(target) = slot {
            self.touch(target, false)?;
        }
        match slot {
            Expr::Name(target) if self.file.settings.iter().all(|s| s.name != *target) => {
                Ok(Action::Set {
                    name: target.clone(),
                    value,
                })
            }
            Expr::Call { name, inputs } if name == "list_item" => match inputs.as_slice() {
                [Expr::Name(list), at] => {
                    self.touch(list, false)?;
                    let at = at.clone();
                    Ok(change(list, Change::Replace { at, value }))
                }
                _ => Err(NO_MAPS.to_owned()),
            },
            _ => Err("it changes an object FlintTrade does not keep".to_owned()),
        }
    }

    /// Whether a list or an object is `na`.
    pub fn is_absent(&self, value: &Val) -> Read<Expr> {
        match value {
            Val::Object(Object {
                there: Some(there), ..
            }) => Ok(value::not(there.clone())),
            _ => Err(UNKNOWN_NA.to_owned()),
        }
    }

    /// An object that is `na`, of the type of another.
    pub fn absent_like(&self, object: &Object) -> Read<Object> {
        self.absent(&object.own)
    }

    /// One object or the other, where it is no matter which was changed.
    pub fn choose_object(&mut self, when: &Expr, then: Object, otherwise: Object) -> Read<Val> {
        if then.own != otherwise.own {
            return Err("it takes one of two objects that differ".to_owned());
        }
        let is_loose = then.home == Home::Loose && otherwise.home == Home::Loose;
        if !is_loose && self.is_changed(&then.own) {
            return Err(TWO_NAMES.to_owned());
        }
        let mut fields = Vec::new();
        for ((named, a), (_, b)) in then.fields.into_iter().zip(otherwise.fields) {
            fields.push((named, self.choose(when, a, b)?));
        }
        let there = match (then.there, otherwise.there) {
            (Some(a), Some(b)) => Some(value::choose_truth(when, a, b)),
            _ => None,
        };
        Ok(Val::Object(Object {
            own: then.own,
            fields,
            there,
            home: Home::Loose,
        }))
    }

    /// `Type.copy(object)` or `object.copy()`.
    pub fn copy_object(&mut self, value: Val) -> Read<Val> {
        let Val::Object(mut object) = value else {
            return Err("it copies something that is not an object".to_owned());
        };
        object.settle(&Home::Loose);
        Ok(Val::Object(object))
    }

    /// `for item in list` and `for [index, item] in list`.
    pub fn repeat_in(
        &mut self,
        statement: &ForInStmt,
        out: &mut Block,
        first: usize,
        depth: u32,
    ) -> Read<()> {
        let list = match self.value(&statement.iterable)? {
            Val::List(list) => list,
            Val::Style => return Err("it goes through a list of drawings".to_owned()),
            _ => return Err("it goes through something that is not a list".to_owned()),
        };
        let body = loops::without_skips(&statement.body)?;
        let comment = self.comment(first, first);
        let wanted = statement.index.as_ref().map_or("turn", |index| &index.name);
        let counter = self.fresh(wanted);
        self.remember_name(&counter, Kind::Number, Place::Rules);
        let mut steps = Block::default();
        let element = &statement.element.name;
        let item = if list.own.is_some() {
            Val::Object(self.at(&list, name(&counter))?)
        } else {
            let target = self.fresh(element);
            self.remember_name(&target, self.kind(&list.first()), Place::Rules);
            let set = Action::Set {
                name: target.clone(),
                value: call("list_item", [list.first(), name(&counter)]),
            };
            steps.push(self.line, set);
            Expr::Name(target).into()
        };
        let mut scope: HashMap<_, _> = [(element.clone(), Bound::Value(item))].into();
        if let Some(index) = &statement.index {
            let index = index.name.clone();
            scope.insert(index, Bound::Value(name(&counter).into()));
        }
        self.lose_moved(&statement.body);
        self.walked.push(list.clone());
        let body = self.loop_block(&body, depth + 1, scope);
        self.walked.pop();
        steps.steps.extend(body.steps);
        steps.origins.extend(body.origins);
        let action = Action::Repeat {
            counter,
            from: num(0.0),
            to: list.size(),
            body: steps.steps,
        };
        out.push_with(self.line, Step { comment, action }, vec![steps.origins]);
        Ok(())
    }

    /// A loop's body, with the names each turn makes. Objects read from lists
    /// before it are of no use in it when a turn may move them for the next.
    pub fn loop_block(
        &mut self,
        body: &[Stmt],
        depth: u32,
        names: HashMap<String, Bound>,
    ) -> Block {
        self.lose_moved(body);
        self.loops.push(self.scopes.len());
        self.scopes.push(names);
        let block = self.block(body, depth);
        self.scopes.pop();
        self.loops.pop();
        block
    }

    /// The lists statements may change; nothing when it could be any.
    fn lists_changed(&self, body: &[Stmt]) -> Option<Vec<ListOf>> {
        let (mut found, mut any) = (Vec::new(), false);
        for statement in body {
            statement.for_each_reassigned_name(&mut |to| any |= to.name.contains('.'));
            live::visit_statement(statement, &mut |part| {
                if self.live.is_live_change(part) {
                    match self.changed_list(part) {
                        Some(list) => found.push(list),
                        None => any = true,
                    }
                }
                true
            });
        }
        (!any).then_some(found)
    }

    /// The list a call changes, when it is one of Pine's own on a name.
    fn changed_list(&self, part: &Pine) -> Option<ListOf> {
        let Pine::Call { callee, args, .. } = part else {
            return None;
        };
        let (of, method) = callee.name.rsplit_once('.')?;
        if self.live.is_changing(method) {
            return None;
        }
        let of = match (of, args.first().map(|arg| &arg.value)) {
            ("array", Some(Pine::Ident(word))) => &word.name,
            ("array", _) => return None,
            _ => of,
        };
        match self.look_up(of)? {
            Bound::Value(Val::List(list)) => Some(list.clone()),
            _ => None,
        }
    }

    /// Whether a loop's body changes a list or a kept value `expr` reads.
    pub fn changes_read(&self, body: &[Stmt], expr: &Expr) -> bool {
        let mut read = Vec::new();
        value::each(expr, &mut |part| {
            if let Expr::Name(name) = part {
                read.push(name.clone());
            }
        });
        match self.lists_changed(body) {
            Some(lists) => lists
                .iter()
                .any(|list| list.parts.iter().any(|(_, part)| read.contains(part))),
            None => reads_list(expr) || read.iter().any(|name| self.slots.contains(name)),
        }
    }

    /// Drops the objects read from lists that statements may change.
    pub fn lose_moved(&mut self, body: &[Stmt]) {
        let mut orders = false;
        for statement in body {
            live::visit_statement(statement, &mut |part| {
                orders |= self.live.is_live_change(part);
                true
            });
        }
        if !orders {
            return;
        }
        let changed = self.lists_changed(body);
        for bound in self.scopes.iter_mut().flat_map(HashMap::values_mut) {
            if let Bound::Value(Val::Object(Object {
                home: Home::At(list, _),
                ..
            })) = bound
                && changed
                    .as_ref()
                    .is_none_or(|changed| changed.iter().any(|known| known.is(list)))
            {
                *bound = Bound::Gone;
            }
        }
    }

    /// One way a question may go. Objects it moves are only gone after it,
    /// and not when it leaves the loop.
    pub fn branch(
        &mut self,
        body: &[Stmt],
        depth: u32,
        held: &[(usize, String, Bound)],
        gone: &mut Vec<(usize, String)>,
    ) -> Block {
        let block = self.block(body, depth);
        let moved = self.put_back(held);
        if !matches!(body.last(), Some(Stmt::Break { .. })) {
            gone.extend(moved);
        }
        block
    }

    pub fn lose_objects(&mut self, gone: Vec<(usize, String)>) {
        for (index, name) in gone {
            self.scopes[index].insert(name, Bound::Gone);
        }
    }

    /// The names that stand for an object in a list, to put back before
    /// another branch is read.
    pub fn in_lists(&self) -> Vec<(usize, String, Bound)> {
        let mut found = Vec::new();
        for (index, scope) in self.scopes.iter().enumerate() {
            for (name, bound) in scope {
                if let Bound::Value(Val::Object(_)) = bound {
                    found.push((index, name.clone(), bound.clone()));
                }
            }
        }
        found
    }

    /// Puts names back, and answers with those that were gone.
    fn put_back(&mut self, names: &[(usize, String, Bound)]) -> Vec<(usize, String)> {
        let mut gone = Vec::new();
        for (index, name, bound) in names {
            if let Some(now @ Bound::Gone) = self.scopes[*index].get_mut(name) {
                *now = bound.clone();
                gone.push((*index, name.clone()));
            }
        }
        gone
    }
}

impl Object {
    fn settle(&mut self, home: &Home) {
        self.home = home.clone();
        for (_, value) in &mut self.fields {
            if let Val::Object(inner) = value {
                inner.settle(home);
            }
        }
    }
}

/// Adds the slots that keep whether each object is there.
fn pair_there(
    object: &Object,
    new: &Object,
    slots: &mut Vec<Expr>,
    values: &mut Vec<Expr>,
) -> Read<()> {
    if let Some(slot) = &object.there {
        slots.push(slot.clone());
        values.push(new.there.clone().ok_or(UNKNOWN_NA)?);
    }
    for ((_, value), (_, new)) in object.fields.iter().zip(&new.fields) {
        if let (Val::Object(inner), Val::Object(new)) = (value, new) {
            pair_there(inner, new, slots, values)?;
        }
    }
    Ok(())
}
