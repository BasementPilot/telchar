//! Telling whether an object is still the one that a program has seen
//! before, without comparing its data.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Stands for the content of a file or writer. A copy gets another one,
/// because it can change in another way.
#[derive(Debug, Default)]
pub(crate) struct Identity(Arc<()>);

impl Clone for Identity {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Identity {
    pub(crate) fn key(&self, number: u32) -> ObjectKey {
        ObjectKey { source: Arc::clone(&self.0), number }
    }
}

/// An object of a certain [`crate::PdfFile`] or [`crate::FileWriter`]. As
/// long as two keys are equal, so is the object and everything that it
/// refers to, so that results can be kept.
#[derive(Debug, Clone)]
pub struct ObjectKey {
    /// It is never freed while there is a key, so that no other file gets the
    /// same address.
    source: Arc<()>,
    number: u32,
}

impl PartialEq for ObjectKey {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number && Arc::ptr_eq(&self.source, &other.source)
    }
}

impl Eq for ObjectKey {}

impl Hash for ObjectKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.source).hash(state);
        self.number.hash(state);
    }
}
