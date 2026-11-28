use crate::Value;

pub type Key = u16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    Data,
    Getter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub keys: Vec<Key>,
    pub kinds: Vec<Property>,
}

impl Shape {
    pub fn data(keys: &[Key]) -> Self {
        Self {
            keys: keys.to_vec(),
            kinds: vec![Property::Data; keys.len()],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Object {
        shape: u32,
        slots: Slots,
        prototype: Option<u32>,
    },
    Array(Slots),
    Closure {
        function: u32,
        captures: Slots,
    },
    Native(u8),
    Generator {
        function: u32,
        pc: u32,
        registers: Vec<Value>,
        done: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slots {
    len: u8,
    values: [Value; 4],
}

impl Slots {
    pub(crate) fn new(values: &[Value]) -> Result<Self, ()> {
        if values.len() > 4 {
            return Err(());
        }
        let mut slots = Self {
            len: values.len() as u8,
            values: [Value::UNDEFINED; 4],
        };
        slots.values[..values.len()].copy_from_slice(values);
        Ok(slots)
    }

    pub(crate) fn as_slice(&self) -> &[Value] {
        &self.values[..usize::from(self.len)]
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Value] {
        &mut self.values[..usize::from(self.len)]
    }

    pub(crate) fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Value> {
        self.as_slice().get(index)
    }

    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut Value> {
        self.as_mut_slice().get_mut(index)
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Value> {
        self.as_slice().iter()
    }
}

impl Cell {
    pub fn bytes(&self) -> u32 {
        let payload = match self {
            Self::Object { slots, .. } => slots.len() * 8 + 12,
            Self::Array(values) => values.len() * 8 + 8,
            Self::Closure { captures, .. } => captures.len() * 8 + 8,
            Self::Native(_) => 8,
            Self::Generator { registers, .. } => registers.len() * 8 + 16,
        };
        (payload + 7 & !7) as u32
    }

    pub fn visit_values(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::Object {
                slots, prototype, ..
            } => {
                if let Some(index) = prototype {
                    visit(Value::reference(*index));
                }
                slots.iter().copied().for_each(&mut visit);
            }
            Self::Array(values) => values.iter().copied().for_each(&mut visit),
            Self::Closure { captures, .. } => captures.iter().copied().for_each(&mut visit),
            Self::Generator { registers, .. } => registers.iter().copied().for_each(&mut visit),
            Self::Native(_) => {}
        }
    }

    pub fn rewrite_values(&mut self, map: &[u32]) {
        let rewrite = |value: &mut Value| {
            if let Some(old) = value.as_ref() {
                *value = Value::reference(map[old as usize]);
            }
        };
        match self {
            Self::Object {
                slots, prototype, ..
            } => {
                if let Some(index) = prototype {
                    *index = map[*index as usize];
                }
                slots.as_mut_slice().iter_mut().for_each(rewrite);
            }
            Self::Array(values) => values.as_mut_slice().iter_mut().for_each(rewrite),
            Self::Closure { captures, .. } => captures.as_mut_slice().iter_mut().for_each(rewrite),
            Self::Generator { registers, .. } => registers.iter_mut().for_each(rewrite),
            Self::Native(_) => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Heap {
    pub(crate) cells: Vec<Cell>,
    pub(crate) charged: u32,
}

impl Heap {
    pub fn cell(&self, index: u32) -> Option<&Cell> {
        self.cells.get(index as usize)
    }

    pub fn cell_mut(&mut self, index: u32) -> Option<&mut Cell> {
        self.cells.get_mut(index as usize)
    }

    pub fn charged(&self) -> u32 {
        self.charged
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}
