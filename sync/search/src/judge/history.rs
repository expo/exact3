use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::Stand;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Point {
    position: u64,
    previous: u32,
    stand: u32,
}

#[derive(Default)]
struct HistoryBook {
    points: Vec<Point>,
    point_ids: HashMap<Point, u32>,
    stands: Vec<Rc<Stand>>,
    stand_ids: HashMap<Rc<Stand>, u32>,
}

/// The server's history at the positions observed by the judge. Forks use one book
/// of immutable points. A point names its exact preceding history and exact stand.
#[derive(Clone, Default)]
pub struct ServerHistory {
    book: Rc<RefCell<HistoryBook>>,
    tip: u32,
}

impl ServerHistory {
    pub(crate) fn id(&self) -> u32 {
        self.tip
    }

    pub(crate) fn position(&self) -> u64 {
        if self.tip == 0 {
            return 0;
        }
        self.book.borrow().points[self.tip as usize - 1].position
    }

    pub fn get(&self, position: &u64) -> Option<Rc<Stand>> {
        let book = self.book.borrow();
        let mut id = self.tip;
        while id != 0 {
            let point = book.points[id as usize - 1];
            if point.position == *position {
                return Some(book.stands[point.stand as usize].clone());
            }
            if point.position < *position {
                break;
            }
            id = point.previous;
        }
        None
    }

    pub fn frontier(&self) -> u64 {
        if self.tip == 0 {
            return 0;
        }
        let book = self.book.borrow();
        let point = book.points[self.tip as usize - 1];
        book.stands[point.stand as usize].frontier
    }

    pub fn insert(&mut self, position: u64, stand: Stand) {
        let mut book = self.book.borrow_mut();
        if self.tip != 0 {
            assert!(book.points[self.tip as usize - 1].position < position);
        }
        let stand = match book.stand_ids.get(&stand) {
            Some(&id) => id,
            None => {
                let id = u32::try_from(book.stands.len()).expect("too many distinct server stands");
                let stand = Rc::new(stand);
                book.stands.push(stand.clone());
                book.stand_ids.insert(stand, id);
                id
            }
        };
        let point = Point {
            position,
            previous: self.tip,
            stand,
        };
        self.tip = match book.point_ids.get(&point) {
            Some(&id) => id,
            None => {
                let id = u32::try_from(book.points.len() + 1).expect("too many history points");
                book.points.push(point);
                book.point_ids.insert(point, id);
                id
            }
        };
    }
}
