//! Module-local transparent type aliases. Expand them before semantic checks
//! so shape, contextual, and effect annotations retain one interpretation.
use super::{
    annotation::{adjacent_type_variable, annotation_tokens},
    ArrayDimension, MigrationProfile, PResult, Parser, TypeAnnotation, TypeAnnotationKind as K,
};
use crate::{lexer::is_ident, Error};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};

const ALIAS_PREFIX: &str = "\0type-alias:";
const MAX_ALIASES: usize = 128;
const MAX_ALIAS_CHAIN: usize = 32;
const MAX_DEPTH: usize = 128;
const MAX_ANNOTATION_NODES: usize = 4096;
const MAX_MODULE_EXPANSION: usize = 65_536;

struct Alias {
    name: String,
    params: Vec<String>,
    body: TypeAnnotation,
}

#[derive(Default)]
pub(super) struct Aliases {
    entries: HashMap<String, Alias>,
    expanded: Cell<usize>,
}

pub(super) fn alias_key(linked: &str) -> String {
    format!("{ALIAS_PREFIX}{linked}")
}

impl Parser {
    pub(super) fn alias_head_at(&self, start: usize) -> Option<usize> {
        if !matches!(self.grammar, MigrationProfile::Current) || !is_ident(self.at(start)) {
            return None;
        }
        match self.at(start + 1) {
            "::=" => Some(start + 1),
            "[" if self.toks[start].end == self.toks[start + 1].start => {
                let end = self.end_of_group(start + 1)?;
                (self.at(end + 1) == "::=").then_some(end + 1)
            }
            _ => None,
        }
    }

    pub(super) fn collect_type_aliases(&mut self) -> PResult<()> {
        let mut keys = Vec::new();
        let mut i = 0;
        while let Some(end) = self.find(i, crate::layout::ITEM_BOUNDARIES, &[]) {
            if let Some(head) = self.alias_head_at(i) {
                let token = &self.toks[i];
                if keys.len() == MAX_ALIASES {
                    return Err(Error::new(
                        token.start,
                        "module type alias count exceeds 128",
                    ));
                }
                if self.native_type_names.contains(&token.text)
                    || builtin_type(&token.text).is_some()
                {
                    return Err(Error::new(
                        token.start,
                        "a type alias cannot replace a built-in type",
                    ));
                }
                let key = alias_key(&self.own_name(&token.text));
                let mut params = Vec::new();
                if head != i + 1 {
                    let mut at = i + 2;
                    loop {
                        let param = adjacent_type_variable(&self.toks, at, self.eof)?;
                        if at + 2 >= head || params.contains(&param.text) {
                            return Err(Error::new(
                                param.start,
                                "duplicate or invalid type alias parameter",
                            ));
                        }
                        params.push(param.text);
                        if params.len() > super::DIRECT_ARITY_LIMIT {
                            return Err(Error::new(
                                param.start,
                                "type aliases admit at most 64 parameters",
                            ));
                        }
                        at += 2;
                        match self.at(at) {
                            "]" if at + 1 == head => break,
                            "," if at + 1 < head => at += 1,
                            _ => {
                                return Err(Error::new(
                                    self.toks[at].start,
                                    "expected a comma or closing bracket in type alias parameters",
                                ))
                            }
                        }
                    }
                }
                let body = self.link_annotation(annotation_tokens(
                    &self.toks[head + 1..end],
                    self.toks[end].start,
                )?)?;
                let mut used = HashSet::new();
                validate_body(self, &params, &body, &mut used)?;
                if let Some(unused) = params.iter().find(|p| !used.contains(p.as_str())) {
                    return Err(Error::new(
                        token.start,
                        format!("unused type alias parameter ~{unused}"),
                    ));
                }
                self.type_aliases.entries.insert(
                    key.clone(),
                    Alias {
                        name: token.text.clone(),
                        params,
                        body,
                    },
                );
                keys.push(key);
            }
            i = end + 1;
        }
        // Check every declared alias, including unused declarations. Place
        // the owner's identity on the stack to make cycles deterministic.
        for key in keys {
            let alias = &self.type_aliases.entries[&key];
            let mut compiler = Expander::new(&self.type_aliases);
            compiler.active.push(&key);
            compiler.expand(&alias.body, &HashMap::new(), 0)?;
        }
        Ok(())
    }

    pub(super) fn expand_type_aliases(
        &self,
        annotation: TypeAnnotation,
    ) -> PResult<TypeAnnotation> {
        if self.type_aliases.entries.is_empty() {
            return Ok(annotation);
        }
        Expander::new(&self.type_aliases).expand(&annotation, &HashMap::new(), 0)
    }
}

fn builtin_type(name: &str) -> Option<usize> {
    Some(match name {
        "n" | "z" | "q" | "d" | "r" | "s" | "b" | "c" | "cx" => 0,
        "array" | "stream" | "query" | "actopt" => 1,
        "actres" | "lens" => 2,
        _ => return None,
    })
}

fn validate_body<'a>(
    parser: &Parser,
    params: &[String],
    node: &'a TypeAnnotation,
    used: &mut HashSet<&'a str>,
) -> PResult<()> {
    let reject = |message| Error::new(node.span.start, message).with_excerpt(node.span.end);
    match &node.kind {
        K::Variable(v) => {
            if !params.contains(v) {
                return Err(reject(format!("undeclared type alias parameter ~{v}")));
            }
            used.insert(v);
        }
        K::Named(name) | K::NamedApply(name, _) => {
            if let Some(arity) = builtin_type(name) {
                let count = match &node.kind {
                    K::NamedApply(_, args) => args.len(),
                    _ => 0,
                };
                if count != arity {
                    return Err(reject(format!(
                        "type {name} expects {arity} type argument(s), found {count}"
                    )));
                }
            } else if !parser.native_type_names.contains(name)
                && !parser.type_scopes[0].values().any(|linked| linked == name)
            {
                return Err(reject(format!("unknown type {name} in type alias")));
            }
        }
        K::Hole | K::ConstructorApply(..) | K::OpenRecord(..) => {
            return Err(reject(
                "type aliases require closed ordinary type expressions".into(),
            ));
        }
        K::EffectAction(row, _) | K::EffectComposedAction(row, _) if !row.variables.is_empty() => {
            return Err(reject(
                "type aliases cannot bind effect-row variables".into(),
            ));
        }
        K::ShapedArray(_, dimensions)
            if dimensions
                .iter()
                .any(|dimension| !matches!(dimension, ArrayDimension::Exact(_))) =>
        {
            return Err(reject(
                "type aliases cannot bind shape variables or computed extents".into(),
            ));
        }
        _ => {}
    }
    for_each_type_child(node, |child| validate_body(parser, params, child, used))
}

struct Expander<'a> {
    aliases: &'a Aliases,
    active: Vec<&'a str>,
    nodes: usize,
}

impl<'a> Expander<'a> {
    fn new(aliases: &'a Aliases) -> Self {
        Self {
            aliases,
            active: Vec::new(),
            nodes: 0,
        }
    }

    fn expand(
        &mut self,
        node: &TypeAnnotation,
        vars: &HashMap<&str, &TypeAnnotation>,
        depth: usize,
    ) -> PResult<TypeAnnotation> {
        let reject = |message| Error::new(node.span.start, message).with_excerpt(node.span.end);
        self.nodes += 1;
        let total = self.aliases.expanded.get();
        if depth >= MAX_DEPTH || self.nodes > MAX_ANNOTATION_NODES || total >= MAX_MODULE_EXPANSION
        {
            return Err(reject("type alias expansion limit exceeded".into()));
        }
        self.aliases.expanded.set(total + 1);
        if let K::Variable(name) = &node.kind {
            if let Some(arg) = vars.get(name.as_str()) {
                // Arguments were already expanded in the caller's scope.
                return self.expand(arg, &HashMap::new(), depth + 1);
            }
        }
        let named = match &node.kind {
            K::Named(name) => Some((name, &[][..])),
            K::NamedApply(name, args) => Some((name, args.as_slice())),
            _ => None,
        };
        if let Some((key, args)) = named {
            if let Some((linked, alias)) = self.aliases.entries.get_key_value(key) {
                if alias.params.len() != args.len() {
                    return Err(reject(format!(
                        "type alias {} expects {} type argument(s), found {}",
                        alias.name,
                        alias.params.len(),
                        args.len()
                    )));
                }
                let args = args
                    .iter()
                    .map(|arg| self.expand(arg, vars, depth + 1))
                    .collect::<PResult<Vec<_>>>()?;
                if self.active.contains(&linked.as_str()) {
                    return Err(reject(format!("cyclic type alias {}", alias.name)));
                }
                if self.active.len() >= MAX_ALIAS_CHAIN {
                    return Err(reject("type alias chain limit exceeded".into()));
                }
                let scope = alias
                    .params
                    .iter()
                    .map(String::as_str)
                    .zip(args.iter())
                    .collect();
                self.active.push(linked);
                let mut result = self.expand(&alias.body, &scope, depth + 1)?;
                self.active.pop();
                result.span = node.span.clone();
                return Ok(result);
            }
        }
        let mut one = |child: &TypeAnnotation| self.expand(child, vars, depth + 1);
        let kind = match &node.kind {
            K::NamedApply(name, args) => K::NamedApply(
                name.clone(),
                args.iter().map(&mut one).collect::<PResult<_>>()?,
            ),
            K::ConstructorApply(name, item) => {
                K::ConstructorApply(name.clone(), Box::new(one(item)?))
            }
            K::ShapedArray(item, dims) => K::ShapedArray(Box::new(one(item)?), dims.clone()),
            K::Optional(item) => K::Optional(Box::new(one(item)?)),
            K::Action(item) => K::Action(Box::new(one(item)?)),
            K::EffectAction(row, item) => K::EffectAction(row.clone(), Box::new(one(item)?)),
            K::EffectComposedAction(row, item) => {
                K::EffectComposedAction(row.clone(), Box::new(one(item)?))
            }
            K::ComposedAction(item) => K::ComposedAction(Box::new(one(item)?)),
            K::Table(item) => K::Table(Box::new(one(item)?)),
            K::PositionalTable(items) => {
                K::PositionalTable(items.iter().map(&mut one).collect::<PResult<_>>()?)
            }
            K::Sequence(item) => K::Sequence(Box::new(one(item)?)),
            K::Tuple(items) => K::Tuple(items.iter().map(&mut one).collect::<PResult<_>>()?),
            K::Dictionary(key, value) => K::Dictionary(Box::new(one(key)?), Box::new(one(value)?)),
            K::Record(fields) => K::Record(
                fields
                    .iter()
                    .map(|(name, t)| Ok((name.clone(), one(t)?)))
                    .collect::<PResult<_>>()?,
            ),
            K::OpenRecord(fields, row) => K::OpenRecord(
                fields
                    .iter()
                    .map(|(name, t)| Ok((name.clone(), one(t)?)))
                    .collect::<PResult<_>>()?,
                row.clone(),
            ),
            K::Result(value, error) => K::Result(Box::new(one(value)?), Box::new(one(error)?)),
            K::Function(args, output) => K::Function(
                args.iter().map(&mut one).collect::<PResult<_>>()?,
                Box::new(one(output)?),
            ),
            K::Primitive(_) | K::Named(_) | K::Variable(_) | K::Hole => node.kind.clone(),
        };
        Ok(node.rebuild(kind))
    }
}

fn for_each_type_child<'a>(
    node: &'a TypeAnnotation,
    mut visit: impl FnMut(&'a TypeAnnotation) -> PResult<()>,
) -> PResult<()> {
    match &node.kind {
        K::NamedApply(_, items) | K::PositionalTable(items) | K::Tuple(items) => {
            items.iter().try_for_each(visit)
        }
        K::ConstructorApply(_, item)
        | K::ShapedArray(item, _)
        | K::Optional(item)
        | K::Action(item)
        | K::EffectAction(_, item)
        | K::EffectComposedAction(_, item)
        | K::ComposedAction(item)
        | K::Table(item)
        | K::Sequence(item) => visit(item),
        K::Dictionary(left, right) | K::Result(left, right) => {
            visit(left)?;
            visit(right)
        }
        K::Record(fields) | K::OpenRecord(fields, _) => {
            fields.iter().try_for_each(|(_, item)| visit(item))
        }
        K::Function(args, output) => {
            args.iter().try_for_each(&mut visit)?;
            visit(output)
        }
        K::Primitive(_) | K::Named(_) | K::Variable(_) | K::Hole => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use crate::{check_source, run_source_with_options, RuntimeOptions};

    #[test]
    fn aliases_expand_through_numbers_arrays_callables_and_actions() {
        let source = r#"reconerr ::
    | rejected s
price ::= money
money ::= d
matrix[~a] ::= [|~a]
outcome[~a] ::= !<~a^reconerr>
pair[~k, ~v] ::= (~k, ~v)
sign ::= money -> money
twice : sign => + . .
amounts : matrix[money] := [|1.25d 2.75d]
report : pair[price, money] := (twice (+/ ,. amounts), +/ ,. amounts)
receive(x: money): outcome[money] := !< (missing x)
missing(x: money): !(money ^ reconerr) := ! =>
    ? (> x 0d) (^1 x) (^0 (rejected "negative"))
!^ =>
    ! print report
    ! print (! (receive 1.25d))
    ! print (! (receive -1.25d))
"#;
        for optimize in [false, true] {
            let output = run_source_with_options(
                source,
                RuntimeOptions {
                    optimize,
                    ..RuntimeOptions::default()
                },
            )
            .unwrap();
            assert_eq!(
                output.stdout,
                "(8.00, 4.00)\nok 1.25\nerr rejected negative\n"
            );
        }
    }

    #[test]
    fn unused_bad_aliases_and_unsaturated_uses_are_rejected() {
        for (source, note) in [
            ("a ::= bname\nbname ::= a\n", "cyclic type alias"),
            ("a[~t] ::= [a[~t]]\n", "cyclic type alias"),
            ("a ::= missing\n", "unknown type missing"),
            ("a ::= ~t\n", "undeclared type alias parameter"),
            ("foo ::= (z\n", "complete type alias declaration"),
            ("fixed[~t] ::= z\n", "unused type alias parameter"),
            (
                "vector[~a, ~a] ::= [~a]\n",
                "duplicate or invalid type alias parameter",
            ),
            ("a ::= [|z | ~n]\n", "cannot bind shape variables"),
            ("money ::= d\nmoney ::= q\n", "duplicate type"),
            (
                "vector[~a] ::= [~a]\nempty : vector := []\n",
                "expects 1 type argument",
            ),
            ("money ::= d\np : money := 1z\n", "cannot unify"),
            (
                "money ::= d\n>> money\n",
                "module-local and cannot be exported",
            ),
            (
                "!^ =>\n    local ::= z\n    ! print 1z\n",
                "must be declared at module root",
            ),
        ] {
            let error = check_source(source).unwrap_err();
            assert!(error.to_string().contains(note), "{source:?}: {error}");
        }
    }

    #[test]
    fn expansion_limits_reject_amplification_without_recursing_forever() {
        let mut source = String::from("pairing[~a] ::= (~a, ~a)\nlayer0 ::= z\n");
        for i in 1..=20 {
            use std::fmt::Write;
            writeln!(source, "layer{i} ::= pairing[layer{}]", i - 1).unwrap();
        }
        let error = check_source(&source).unwrap_err();
        assert!(
            error.to_string().contains("alias expansion limit"),
            "{error}"
        );
    }

    #[test]
    fn alias_ascribes_shape_in_the_same_way_as_an_explicit_type() {
        let good = "pair[~a] ::= [|~a | 2]\na: pair[z] := [|1z 2z]\n";
        check_source(good).unwrap();
        let bad = "pair[~a] ::= [|~a | 2]\na: pair[z] := [|1z 2z 3z]\n";
        assert!(check_source(bad).is_err());
    }
}
