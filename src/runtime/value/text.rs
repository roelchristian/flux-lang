//! An owned runtime string and its shared live allocation lease.
use super::super::{resources, NumericResult};
use std::{fmt, hash, ops::Deref, rc::Rc};

#[derive(Clone)]
pub(in crate::hir_eval) struct Text(Rc<Storage>);

struct Storage {
    bytes: String,
    _memory: resources::MemoryReservation,
}

impl Text {
    fn reserve(capacity: usize) -> NumericResult<resources::MemoryReservation> {
        // Rc ownership and tracked string storage are owned by the same value.
        let bytes = std::mem::size_of::<Storage>()
            .checked_add(2 * std::mem::size_of::<usize>())
            .and_then(|header| header.checked_add(capacity))
            .ok_or(resources::TRACKED_MEMORY_LIMIT)?;
        resources::reserve_classified(bytes, resources::ReservationClass::Text)
    }

    pub(in crate::hir_eval) fn copy(value: &str) -> NumericResult<Self> {
        Self::build(value.len(), |bytes| bytes.push_str(value))
    }

    /// Construct a result whose UTF-8 byte count has already been checked.
    pub(in crate::hir_eval) fn build(
        len: usize,
        write: impl FnOnce(&mut String),
    ) -> NumericResult<Self> {
        Self::try_build(len, |out| {
            write(out);
            Ok(())
        })
    }

    /// As `build`, but drop both the buffer and reservation if writing fails.
    pub(in crate::hir_eval) fn try_build(
        len: usize,
        write: impl FnOnce(&mut String) -> NumericResult<()>,
    ) -> NumericResult<Self> {
        let memory = Self::reserve(len)?;
        let mut bytes = String::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| resources::TRACKED_MEMORY_LIMIT)?;
        write(&mut bytes)?;
        debug_assert_eq!(bytes.len(), len);
        Ok(Self(Rc::new(Storage {
            bytes,
            _memory: memory,
        })))
    }

    /// Transfer an already constructed host/library buffer without cloning it.
    /// Its producing scratch and external-byte admission are separate policies.
    pub(in crate::hir_eval) fn adopt(bytes: String) -> NumericResult<Self> {
        let memory = Self::reserve(bytes.capacity())?;
        Ok(Self(Rc::new(Storage {
            bytes,
            _memory: memory,
        })))
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0.bytes
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self
    }
}

impl std::borrow::Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Text {}

impl PartialOrd for Text {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Text {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        str::cmp(self, other)
    }
}

impl hash::Hash for Text {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        str::hash(self, state);
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_eval::RuntimeOptions;

    #[test]
    fn text_reservation_survives_shared_handles_and_nested_runtime_scopes() {
        let options = RuntimeOptions {
            resources: crate::hir_eval::ResourcePolicy {
                max_memory: 3072,
                ..Default::default()
            },
            ..Default::default()
        };
        let _outer = resources::enter(options).unwrap();
        let before = resources::available_memory();
        let text = Text::copy(&"s".repeat(1500)).unwrap();
        let after = resources::available_memory();
        assert!(before - after >= 1500);
        let alias = text.clone();
        assert_eq!(resources::available_memory(), after);
        {
            let _inner = resources::enter(options).unwrap();
            drop(text);
            assert_eq!(resources::available_memory(), before);
            let inner = Text::copy(&"i".repeat(1500)).unwrap();
            assert_eq!(inner.len(), 1500);
            assert!(Text::copy(&"x".repeat(1500)).is_err());
        }
        assert_eq!(resources::available_memory(), after);
        assert_eq!(alias.len(), 1500);
        assert!(Text::copy(&"x".repeat(1500)).is_err());
        drop(alias);
        assert_eq!(resources::available_memory(), before);
    }

    #[test]
    fn failed_text_write_releases_live_reservation() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        let before = resources::available_memory();
        assert_eq!(
            Text::try_build(1024, |out| {
                assert!(resources::available_memory() < before);
                out.push_str("partial");
                Err("test write interrupted")
            })
            .unwrap_err(),
            "test write interrupted"
        );
        assert_eq!(resources::available_memory(), before);
    }

    #[test]
    fn known_length_preflight_does_not_build_a_rejected_value() {
        let _scope = resources::enter(RuntimeOptions::default()).unwrap();
        assert!(Text::build(usize::MAX, |_| panic!("precedence: reserve before write")).is_err());
    }
}
