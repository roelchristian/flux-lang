//! Move-only storage for checked invocation operands. Small calls do not need
//! a heap buffer. Larger and externally materialized argument bundles keep
//! their original allocation and ownership.
pub(in crate::hir_eval) enum CallArgs<T> {
    Empty,
    Unary([T; 1]),
    Binary([T; 2]),
    Owned(Vec<T>),
}

impl<T> CallArgs<T> {
    pub(in crate::hir_eval) fn unary(value: T) -> Self {
        Self::Unary([value])
    }

    /// Collect a known operand count without allocating for zero to two
    /// arguments. Visit operands in exactly the order supplied.
    pub(in crate::hir_eval) fn try_from_exact<E>(
        mut items: impl ExactSizeIterator<Item = Result<T, E>>,
    ) -> Result<Self, E> {
        Ok(match items.len() {
            0 => Self::Empty,
            1 => Self::unary(items.next().expect("one argument")?),
            2 => Self::Binary([
                items.next().expect("first argument")?,
                items.next().expect("second argument")?,
            ]),
            _ => Self::Owned(items.collect::<Result<_, _>>()?),
        })
    }

    pub(in crate::hir_eval) fn from_exact(items: impl ExactSizeIterator<Item = T>) -> Self {
        Self::try_from_exact(items.map(Ok::<_, std::convert::Infallible>))
            .expect("infallible argument collection")
    }

    pub(in crate::hir_eval) fn is_owned(&self) -> bool {
        matches!(self, Self::Owned(_))
    }

    pub(in crate::hir_eval) fn capacity(&self) -> usize {
        match self {
            Self::Owned(values) => values.capacity(),
            _ => self.len(),
        }
    }

    pub(in crate::hir_eval) fn into_vec(self) -> Vec<T> {
        match self {
            Self::Owned(values) => values,
            Self::Empty => Vec::new(),
            Self::Unary(values) => Vec::from(values),
            Self::Binary(values) => Vec::from(values),
        }
    }
}

impl<T> std::ops::Deref for CallArgs<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Empty => &[],
            Self::Unary(values) => values,
            Self::Binary(values) => values,
            Self::Owned(values) => values,
        }
    }
}

impl<T> std::ops::DerefMut for CallArgs<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Self::Empty => &mut [],
            Self::Unary(values) => values,
            Self::Binary(values) => values,
            Self::Owned(values) => values,
        }
    }
}

impl<T> IntoIterator for CallArgs<T> {
    type Item = T;
    type IntoIter = CallArgIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            Self::Empty => CallArgIter::Inline([None, None].into_iter().flatten()),
            Self::Unary([value]) => CallArgIter::Inline([Some(value), None].into_iter().flatten()),
            Self::Binary([a, b]) => CallArgIter::Inline([Some(a), Some(b)].into_iter().flatten()),
            Self::Owned(values) => CallArgIter::Owned(values.into_iter()),
        }
    }
}

pub(in crate::hir_eval) enum CallArgIter<T> {
    Inline(std::iter::Flatten<std::array::IntoIter<Option<T>, 2>>),
    Owned(std::vec::IntoIter<T>),
}

impl<T> Iterator for CallArgIter<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Self::Inline(values) => values.next(),
            Self::Owned(values) => values.next(),
        }
    }
}
