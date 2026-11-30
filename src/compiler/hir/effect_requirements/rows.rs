//! Bounded, symbolic upper bounds for the requirements of forcing an action.
//! These names have a separate sort from type and record-row variables. No row
//! can issue runtime authority, and an opaque legacy action never proves a bound.
#[cfg(test)]
use crate::HostCapability;

pub(super) const VAR_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct EffectOwner(usize);

impl EffectOwner {
    /// The eventual consumer must issue owner IDs in its own lexical namespace.
    pub(super) const fn new(id: usize) -> Self {
        Self(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct EffectVar {
    owner: EffectOwner,
    index: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::compiler::hir) struct EffectScope {
    owner: EffectOwner,
    count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RowError {
    Complexity,
    Unresolved,
    Duplicate,
    #[cfg(test)]
    RenameCollision,
}

impl EffectScope {
    pub(super) fn new(owner: EffectOwner, count: usize) -> Result<Self, RowError> {
        if count > VAR_LIMIT {
            return Err(RowError::Complexity);
        }
        Ok(Self { owner, count })
    }

    pub(super) fn var(self, index: usize) -> Result<EffectVar, RowError> {
        if index >= self.count {
            return Err(RowError::Unresolved);
        }
        Ok(EffectVar {
            owner: self.owner,
            index,
        })
    }

    fn contains(self, var: EffectVar) -> bool {
        var.owner == self.owner && var.index < self.count
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Bound {
    Unknown,
    Join { fixed: u16, vars: Vec<EffectVar> },
}

/// Canonical set union of fixed capabilities and sorted, distinct variables.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compiler::hir) struct EffectRow(Bound);

impl EffectRow {
    pub(super) const UNKNOWN: Self = Self(Bound::Unknown);
    pub(super) const EMPTY: Self = Self(Bound::Join {
        fixed: 0,
        vars: Vec::new(),
    });

    pub(super) const fn from_mask(fixed: u16) -> Self {
        Self(Bound::Join {
            fixed,
            vars: Vec::new(),
        })
    }

    pub(super) fn closed_mask(&self) -> Option<u16> {
        match &self.0 {
            Bound::Join { fixed, vars } if vars.is_empty() => Some(*fixed),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn fixed(capabilities: &[HostCapability]) -> Self {
        Self::from_mask(capabilities.iter().fold(0, |set, cap| set | *cap as u16))
    }

    pub(super) fn variable(scope: EffectScope, var: EffectVar) -> Result<Self, RowError> {
        if !scope.contains(var) {
            return Err(RowError::Unresolved);
        }
        Ok(Self(Bound::Join {
            fixed: 0,
            vars: vec![var],
        }))
    }

    fn admit(&self, scope: EffectScope) -> Result<(), RowError> {
        match &self.0 {
            Bound::Join { vars, .. } if vars.iter().any(|v| !scope.contains(*v)) => {
                Err(RowError::Unresolved)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn union(&self, rhs: &Self, scope: EffectScope) -> Result<Self, RowError> {
        self.admit(scope)?;
        rhs.admit(scope)?;
        let (
            Bound::Join { fixed, vars },
            Bound::Join {
                fixed: other,
                vars: rest,
            },
        ) = (&self.0, &rhs.0)
        else {
            return Ok(Self::UNKNOWN);
        };
        // Both sides already have at most VAR_LIMIT entries. Sort and dedup a
        // bounded allocation; an admitted same-scope union cannot exceed count.
        let mut joined = vars.clone();
        joined.extend(rest);
        joined.sort_unstable();
        joined.dedup();
        Ok(Self(Bound::Join {
            fixed: fixed | other,
            vars: joined,
        }))
    }

    /// Sound syntactic upper bound under all assignments to the admitted
    /// variables. Unknown may widen a known row, never the reverse.
    pub(super) fn is_bounded_by(&self, rhs: &Self, scope: EffectScope) -> Result<bool, RowError> {
        self.admit(scope)?;
        rhs.admit(scope)?;
        Ok(match (&self.0, &rhs.0) {
            (_, Bound::Unknown) => true,
            (Bound::Unknown, _) => false,
            (
                Bound::Join { fixed, vars },
                Bound::Join {
                    fixed: other,
                    vars: rest,
                },
            ) => fixed & !other == 0 && vars.iter().all(|v| rest.binary_search(v).is_ok()),
        })
    }

    /// Simultaneous, total, capture-free substitution between lexical scopes.
    /// Destination variables are checked even in bindings unused by this row.
    pub(super) fn substitute(
        &self,
        source: EffectScope,
        destination: EffectScope,
        bindings: &[(EffectVar, Self)],
    ) -> Result<Self, RowError> {
        self.admit(source)?;
        if bindings.len() > VAR_LIMIT {
            return Err(RowError::Complexity);
        }
        let mut table = [None; VAR_LIMIT];
        for (var, replacement) in bindings {
            if !source.contains(*var) {
                return Err(RowError::Unresolved);
            }
            replacement.admit(destination)?;
            if table[var.index].replace(replacement).is_some() {
                return Err(RowError::Duplicate);
            }
        }
        if table[..source.count].iter().any(Option::is_none) {
            return Err(RowError::Unresolved);
        }
        let Bound::Join { fixed, vars } = &self.0 else {
            return Ok(Self::UNKNOWN);
        };
        let mut out = Self(Bound::Join {
            fixed: *fixed,
            vars: Vec::new(),
        });
        for var in vars {
            out = out.union(table[var.index].ok_or(RowError::Unresolved)?, destination)?;
        }
        Ok(out)
    }

    #[cfg(test)]
    pub(super) fn rename(
        &self,
        source: EffectScope,
        destination: EffectScope,
        names: &[(EffectVar, EffectVar)],
    ) -> Result<Self, RowError> {
        if names.len() > VAR_LIMIT {
            return Err(RowError::Complexity);
        }
        let mut seen = [false; VAR_LIMIT];
        let mut bindings = Vec::with_capacity(names.len());
        for (old, new) in names {
            let replacement = Self::variable(destination, *new)?;
            if std::mem::replace(&mut seen[new.index], true) {
                return Err(RowError::RenameCollision);
            }
            bindings.push((*old, replacement));
        }
        self.substitute(source, destination, &bindings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HostCapability::*;

    fn scope(owner: usize, count: usize) -> EffectScope {
        EffectScope::new(EffectOwner::new(owner), count).unwrap()
    }

    fn var(scope: EffectScope, index: usize) -> EffectRow {
        EffectRow::variable(scope, scope.var(index).unwrap()).unwrap()
    }

    #[test]
    fn joins_are_canonical_and_inclusion_is_directional() {
        let s = scope(1, 2);
        let x = var(s, 0);
        let y = var(s, 1);
        let file = EffectRow::fixed(&[FileRead, FileRead]);
        let xy = x.union(&y, s).unwrap();
        assert_eq!(xy, y.union(&x, s).unwrap());
        assert_eq!(xy, xy.union(&x, s).unwrap());
        let all = file.union(&xy, s).unwrap();
        assert!(x.is_bounded_by(&all, s).unwrap());
        assert!(EffectRow::EMPTY.is_bounded_by(&all, s).unwrap());
        assert!(!all.is_bounded_by(&xy, s).unwrap());
        assert!(!y.is_bounded_by(&x, s).unwrap());
    }

    #[test]
    fn unknown_is_absorbing_but_does_not_bypass_admission() {
        let s = scope(1, 1);
        let foreign = var(scope(2, 1), 0);
        assert_eq!(
            EffectRow::UNKNOWN.union(&var(s, 0), s),
            Ok(EffectRow::UNKNOWN)
        );
        assert_eq!(
            EffectRow::UNKNOWN.union(&foreign, s),
            Err(RowError::Unresolved)
        );
        assert!(!EffectRow::UNKNOWN
            .is_bounded_by(&EffectRow::fixed(&[Clock]), s)
            .unwrap());
        assert!(var(s, 0).is_bounded_by(&EffectRow::UNKNOWN, s).unwrap());
    }

    #[test]
    fn alpha_renaming_is_owner_scoped_and_injective() {
        let s = scope(1, 2);
        let d = scope(2, 2);
        let (sx, sy, dx, dy) = (
            s.var(0).unwrap(),
            s.var(1).unwrap(),
            d.var(0).unwrap(),
            d.var(1).unwrap(),
        );
        let x = var(s, 0);
        assert_eq!(x.rename(s, d, &[(sx, dy), (sy, dx)]), Ok(var(d, 1)));
        assert_eq!(
            x.rename(s, d, &[(sx, dx), (sy, dx)]),
            Err(RowError::RenameCollision)
        );
        assert_eq!(x.rename(s, d, &[(sx, dx)]), Err(RowError::Unresolved));
        assert_eq!(
            x.rename(s, d, &[(sx, dx), (sx, dy)]),
            Err(RowError::Duplicate)
        );
        assert_eq!(
            x.rename(s, d, &[(sx, dx), (sy, sx)]),
            Err(RowError::Unresolved)
        );
    }

    #[test]
    fn substitution_checks_unused_bindings_and_preserves_fixed_labels() {
        let s = scope(1, 2);
        let d = scope(2, 1);
        let sx = s.var(0).unwrap();
        let sy = s.var(1).unwrap();
        let x = var(s, 0).union(&EffectRow::fixed(&[FileRead]), s).unwrap();
        let y = var(d, 0);
        let clocked = y.union(&EffectRow::fixed(&[Clock]), d).unwrap();
        let expected = y.union(&EffectRow::fixed(&[Clock, FileRead]), d).unwrap();
        assert_eq!(
            x.substitute(s, d, &[(sy, EffectRow::UNKNOWN), (sx, clocked)]),
            Ok(expected)
        );
        assert_eq!(
            x.substitute(s, d, &[(sx, EffectRow::UNKNOWN), (sy, y.clone())]),
            Ok(EffectRow::UNKNOWN)
        );
        assert_eq!(
            x.substitute(s, d, &[(sx, y), (sy, var(s, 1))]),
            Err(RowError::Unresolved)
        );
    }

    #[test]
    fn variable_and_substitution_complexity_are_bounded() {
        assert_eq!(
            EffectScope::new(EffectOwner::new(0), VAR_LIMIT + 1),
            Err(RowError::Complexity)
        );
        let s = scope(1, VAR_LIMIT);
        let mut full = EffectRow::EMPTY;
        for i in 0..VAR_LIMIT {
            full = full.union(&var(s, i), s).unwrap();
        }
        assert_eq!(full.union(&full, s), Ok(full.clone()));
        assert_eq!(s.var(VAR_LIMIT), Err(RowError::Unresolved));
        let too_many = vec![(s.var(0).unwrap(), EffectRow::EMPTY); VAR_LIMIT + 1];
        assert_eq!(full.substitute(s, s, &too_many), Err(RowError::Complexity));
    }
}
