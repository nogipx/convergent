use crate::{Crdt, MergeError};
use std::{
    any::{type_name, Any},
    marker::PhantomData,
    sync::Arc,
};

/// Associates a stable wire identifier with a concrete CRDT and payload type.
pub struct CrdtFieldType<T> {
    id: String,
    marker: PhantomData<fn() -> T>,
}

impl<T: Crdt + PartialEq + 'static> CrdtFieldType<T> {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            marker: PhantomData,
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn wrap(&self, value: T) -> CrdtMapField {
        CrdtMapField {
            id: self.id.clone(),
            state: Arc::new(value),
        }
    }
    pub fn read<'a>(&self, field: &'a CrdtMapField) -> Result<&'a T, MergeError> {
        if self.id == field.id {
            if let Some(state) = field.state.as_any().downcast_ref() {
                return Ok(state);
            }
        }
        Err(MergeError::mismatch(
            &self.id,
            type_name::<T>(),
            &field.id,
            field.state.name(),
        ))
    }
}

trait FieldState {
    fn as_any(&self) -> &dyn Any;
    fn name(&self) -> &'static str;
    fn equals(&self, other: &dyn FieldState) -> bool;
    fn empty(&self) -> Arc<dyn FieldState>;
    fn merge(
        &self,
        other: &dyn FieldState,
        compose: bool,
    ) -> Result<Arc<dyn FieldState>, MergeError>;
}
impl<T: Crdt + PartialEq + 'static> FieldState for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn name(&self) -> &'static str {
        type_name::<T>()
    }
    fn equals(&self, other: &dyn FieldState) -> bool {
        other.as_any().downcast_ref::<T>() == Some(self)
    }
    fn empty(&self) -> Arc<dyn FieldState> {
        Arc::new(Crdt::empty(self))
    }
    fn merge(
        &self,
        other: &dyn FieldState,
        compose: bool,
    ) -> Result<Arc<dyn FieldState>, MergeError> {
        let incoming = other.as_any().downcast_ref::<T>().ok_or_else(|| {
            MergeError::new(format!(
                "expected {}, got {}",
                type_name::<T>(),
                other.name()
            ))
        })?;
        let merged = if compose {
            self.try_compose(incoming)?
        } else {
            self.try_join(incoming)?
        };
        Ok(Arc::new(merged))
    }
}

#[derive(Clone)]
pub struct CrdtMapField {
    id: String,
    state: Arc<dyn FieldState>,
}
impl CrdtMapField {
    pub fn type_id(&self) -> &str {
        &self.id
    }
    fn merge(&self, other: &Self, compose: bool) -> Result<Self, MergeError> {
        if self.id != other.id || self.state.as_any().type_id() != other.state.as_any().type_id() {
            return Err(MergeError::mismatch(
                &self.id,
                self.state.name(),
                &other.id,
                other.state.name(),
            ));
        }
        Ok(Self {
            id: self.id.clone(),
            state: self.state.merge(other.state.as_ref(), compose)?,
        })
    }
}
impl PartialEq for CrdtMapField {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.state.equals(other.state.as_ref())
    }
}
impl std::hash::Hash for CrdtMapField {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // User-defined CRDTs only require PartialEq. Both discriminators are
        // shared by equal fields even when their payload has no Hash implementation.
        self.id.hash(state);
        self.state.as_any().type_id().hash(state);
    }
}
impl std::fmt::Debug for CrdtMapField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CrdtMapField")
            .field(&self.id)
            .field(&self.state.name())
            .finish()
    }
}
impl Crdt for CrdtMapField {
    fn empty(&self) -> Self {
        Self {
            id: self.id.clone(),
            state: self.state.empty(),
        }
    }
    fn join(&self, other: &Self) -> Self {
        self.try_join(other).expect("incompatible CRDT fields")
    }
    fn compose(&self, other: &Self) -> Self {
        self.try_compose(other).expect("incompatible CRDT fields")
    }
    fn try_join(&self, other: &Self) -> Result<Self, MergeError> {
        self.merge(other, false)
    }
    fn try_compose(&self, other: &Self) -> Result<Self, MergeError> {
        self.merge(other, true)
    }
}
