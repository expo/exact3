//! Borrowed VM input column.

/// A read-only column of evaluation inputs.
pub struct Column<'a, T>(&'a [T]);

impl<T> Copy for Column<'_, T> {}
impl<T> Clone for Column<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, T> Column<'a, T> {
    /// Number of inputs in this column.
    pub fn len(self) -> usize {
        self.0.len()
    }
    /// Whether this column has no inputs.
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }
    /// Read one input by index.
    pub fn get(self, index: usize) -> Option<&'a T> {
        self.0.get(index)
    }
    /// Iterate over inputs.
    pub fn iter(self) -> std::slice::Iter<'a, T> {
        self.0.iter()
    }
    /// Clone inputs into a vector.
    pub fn to_vec(self) -> Vec<T>
    where
        T: Clone,
    {
        self.0.to_vec()
    }
}

impl<'a, T> IntoIterator for Column<'a, T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, T> From<&'a [T]> for Column<'a, T> {
    fn from(slice: &'a [T]) -> Self {
        Self(slice)
    }
}
impl<'a, T, const N: usize> From<&'a [T; N]> for Column<'a, T> {
    fn from(array: &'a [T; N]) -> Self {
        Self(array)
    }
}
impl<'a, T> From<&'a Vec<T>> for Column<'a, T> {
    fn from(vec: &'a Vec<T>) -> Self {
        Self(vec.as_slice())
    }
}
impl<'a, T> std::ops::Index<usize> for Column<'a, T> {
    type Output = T;
    fn index(&self, index: usize) -> &T {
        &self.0[index]
    }
}
