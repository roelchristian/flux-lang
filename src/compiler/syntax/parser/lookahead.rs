//! Delimiter-aware declaration discovery and callable arity hoisting.

use super::{tacit::PendingArities, Binding, PResult, Parser, Prelude, DIRECT_ARITY_LIMIT};
use crate::{
    lexer::{is_ident, Delimiter},
    Error,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

impl Parser {
    /// Match normalized delimiters once before parsing. The same index
    /// serves body discovery and nested evidence scopes without rescanning.
    pub(super) fn index_groups(&mut self) {
        self.group_ends.resize(self.toks.len(), 0);
        let mut stack = Vec::new();
        for (index, token) in self.toks.iter().enumerate() {
            if let Some(delimiter) = Delimiter::opening(&token.text) {
                stack.push((delimiter, index));
            } else if let Some(end) = Delimiter::closing(&token.text) {
                if let Some((_, open)) = stack.pop().filter(|(delimiter, _)| *delimiter == end) {
                    self.group_ends[open] = index;
                } else {
                    stack.clear();
                }
            }
        }
    }

    pub(super) fn end_of_group(&self, from: usize) -> Option<usize> {
        if let Some(&end) = self.group_ends.get(from) {
            return (end != 0).then_some(end);
        }
        // Import discovery can run before this index is needed for parsing.

        let mut ends = vec![Delimiter::opening(self.at(from))?];
        for i in from + 1..self.toks.len() {
            let s = self.at(i);
            if let Some(c) = Delimiter::opening(s) {
                ends.push(c);
            } else if let Some(end) = Delimiter::closing(s) {
                if ends.pop() != Some(end) {
                    return None;
                }
                if ends.is_empty() {
                    return Some(i);
                }
            }
        }
        None
    }
    // Find a delimiter without looking through nested parenthesis, sequence or brace groups.
    pub(super) fn find(&self, mut i: usize, wanted: &[&str], stops: &[&str]) -> Option<usize> {
        while i < self.toks.len() {
            let s = self.at(i);
            if wanted.contains(&s) {
                return Some(i);
            }
            if stops.contains(&s) || Delimiter::closing(s).is_some() {
                return None;
            }
            if Delimiter::opening(s).is_some() {
                i = self.end_of_group(i)? + 1;
            } else {
                i += 1;
            }
        }
        None
    }
    fn type_head(&self, i: usize) -> Option<usize> {
        if self.at(i + 1) == "::" {
            return Some(i + 1);
        }
        if self.at(i + 1) != "[" || self.toks[i].end != self.toks[i + 1].start {
            return None;
        }
        let end = self.end_of_group(i + 1)?;
        (self.at(end + 1) == "::").then_some(end + 1)
    }
    pub(super) fn arity_header_at(&self, i: usize) -> bool {
        self.at(i + 1) == "/" && matches!(self.at(i + 3), ":=" | "=>" | ":" | ":#" | "|")
    }
    /// The layout translator retains the arrow only for declaration
    /// bodies, not for a record or other value in expression position.
    pub(super) fn implicit_tacit_open_at(&self, i: usize) -> Option<usize> {
        let arrow = match self.at(i + 1) {
            "=>" => Some(i + 1),
            ":" | ":#" => self.find(i + 2, &["=>"], &[";", crate::layout::ITEM_BOUNDARY, ":="]),
            _ => None,
        };
        arrow.map(|j| j + 1).filter(|j| {
            self.toks
                .get(*j)
                .is_some_and(|open| open.text == "{" && open.start == open.end)
        })
    }

    pub(super) fn declared_arity(&self, i: usize) -> PResult<(usize, Range<usize>)> {
        let [name, slash, count] = &self.toks[i..i + 3] else {
            unreachable!("arity candidates have at least three tokens");
        };
        if name.end != slash.start || slash.end != count.start {
            return Err(
                Error::new(slash.start, "write callable arity adjacent as `name/arity`")
                    .with_excerpt(count.end),
            );
        }
        let arity = count.text.bytes().all(|byte| byte.is_ascii_digit())
            .then(|| count.text.parse::<usize>().ok())
            .flatten()
            .filter(|n| (1..=DIRECT_ARITY_LIMIT).contains(n))
            .ok_or_else(|| Error::new(count.start, format!(
                "callable arity must be an unsuffixed positive integer from 1 to {DIRECT_ARITY_LIMIT}"
            ))
            .with_excerpt(count.end)
            .with_expected(format!("an unsuffixed integer from 1 to {DIRECT_ARITY_LIMIT}"), format!("`{}`", count.text)))?;
        Ok((arity, count.start..count.end))
    }
    pub(super) fn unary_callback_marker(&self, name: usize) -> PResult<()> {
        if !matches!(
            self.grammar,
            super::MigrationProfile::Current
                | super::MigrationProfile::PreApplicatio
                | super::MigrationProfile::PreEconomia
        ) || !matches!(self.at(name + 3), ":" | ":#")
            || self.declared_arity(name)?.0 != 1
        {
            return Err(Error::new(
                self.toks[name].start,
                "a callback parameter needs an adjacent `name/1` and a function type",
            ));
        }
        Ok(())
    }

    pub(super) fn def_at(&self, i: usize) -> bool {
        if self.at(i) == crate::lexer::NOTATIO_SYMBOL {
            return self.surface_syntax() == super::SyntaxPolicy::Canonical
                && self.arity_header_at(i);
        }
        if !is_ident(self.at(i)) {
            return false;
        }
        match self.at(i + 1) {
            ":=" | "::" => true,
            "[" => self.type_head(i).is_some(),
            "/" => self.arity_header_at(i),
            "=>" | ":" | ":#" if self.implicit_tacit_open_at(i).is_some() => true,
            ":" | ":#" => self
                .find(i + 2, &[":="], crate::layout::ITEM_BOUNDARIES)
                .is_some(),
            "(" => self.end_of_group(i + 1).is_some_and(|j| {
                self.at(j + 1) == ":="
                    || (matches!(self.at(j + 1), ":" | ":#")
                        && self
                            .find(j + 2, &[":="], crate::layout::ITEM_BOUNDARIES)
                            .is_some())
            }),
            _ => false,
        }
    }
    pub(super) fn prepass(&self, mut i: usize, root: bool) -> PResult<Prelude> {
        let mut names = HashSet::new();
        let mut type_names = HashSet::new();
        let mut hoisted = HashMap::new();
        let mut pending = PendingArities::default();
        loop {
            let n = self.at(i).to_owned();
            if matches!(n.as_str(), "" | "}") {
                break;
            }
            if self.destructure_at(i, ":=") {
                let (_, _, binders) = self.binding_pattern(i)?;
                for at in binders {
                    let name = self.at(at).to_owned();
                    if !names.insert(name.clone()) {
                        return Err(Error::new(
                            self.toks[at].start,
                            format!("duplicate binding `{name}`"),
                        ));
                    }
                    if root {
                        hoisted.insert(name, Binding::Value);
                    } else if self.infers_tacit_inputs() {
                        pending.local_values.push(at);
                    }
                }
            } else if self.alias_head_at(i).is_some() {
                if !root {
                    return Err(Error::new(
                        self.toks[i].start,
                        "type aliases must be declared at module root",
                    ));
                }
                if !type_names.insert(n.clone()) {
                    return Err(Error::new(
                        self.toks[i].start,
                        format!("duplicate type {n}"),
                    ));
                }
            } else if self.def_at(i) {
                let type_head = self.type_head(i);
                let is_type = type_head.is_some();
                if is_type && matches!(n.as_str(), "array" | "cx") {
                    return Err(Error::new(
                        self.toks[i].start,
                        format!("`{n}` is a built-in type name and cannot be redeclared"),
                    ));
                }
                let is_sum =
                    type_head.is_some_and(|h| self.at(h + 1) == "{" && self.at(h + 2) == "|");
                let head = type_head.unwrap_or(i + 1);
                if is_type && !type_names.insert(n.clone()) {
                    return Err(Error::new(
                        self.toks[i].start,
                        format!("duplicate type `{n}`"),
                    ));
                }
                let b = match self.at(head) {
                    "::" if is_sum => {
                        let mut j = head + 2;
                        while self.at(j) == "|" {
                            let (v, next) = self.variant_at(j)?;
                            if !names.insert(v.name.clone()) {
                                return Err(Error::new(
                                    v.start,
                                    format!("duplicate binding `{}`", v.name),
                                ));
                            }
                            hoisted.insert(v.name, Binding::Constructor(v.payload.len()));
                            j = next;
                        }
                        None
                    }
                    "::" => Some(Binding::Record),
                    "/" => Some(Binding::direct(self.declared_arity(i)?.0)),
                    "=>" | ":" | ":#" if self.implicit_tacit_open_at(i).is_some() => {
                        let open = self.implicit_tacit_open_at(i).unwrap();
                        if self.infers_tacit_inputs() && self.at(open + 1) != super::CLAUSAL_BODY {
                            pending.candidates.push((i, open));
                        }
                        Some(Binding::direct(1))
                    }
                    "(" => {
                        let end = self.end_of_group(i + 1).ok_or_else(|| {
                            Error::new(self.toks[i].start, "unclosed parameter list")
                        })?;
                        let mut j = i + 2;
                        let mut count = 0;
                        let mut callbacks = 0;
                        while j < end {
                            if self.at(j + 1) == "/" {
                                self.unary_callback_marker(j)?;
                                if count >= u64::BITS as usize {
                                    return Err(Error::new(
                                        self.toks[j].start,
                                        "callback positions are limited to the first 64 parameters",
                                    ));
                                }
                                callbacks |= 1 << count;
                            }
                            count += 1;
                            let Some(comma) = self.find(j, &[","], &[")"]) else {
                                break;
                            };
                            j = comma + 1;
                        }
                        Some(Binding::Callable(count, callbacks))
                    }
                    _ if root => Some(Binding::Value),
                    _ => None,
                };
                if !is_sum && !names.insert(n.clone()) {
                    return Err(Error::new(
                        self.toks[i].start,
                        format!("duplicate binding `{n}`"),
                    ));
                }
                if let Some(b) = b {
                    hoisted.insert(n, b);
                } else if !is_type && self.infers_tacit_inputs() {
                    pending.local_values.push(i);
                }
            }
            let Some(end) = self.find(i, crate::layout::ITEM_BOUNDARIES, &[]) else {
                break;
            };
            i = end + 1;
        }
        Ok((hoisted, type_names, pending))
    }
}
