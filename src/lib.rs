//! An offline, in-memory inventory simulator.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u32,
    pub name: &'static str,
    pub quantity: u32,
    pub category: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Simulator {
    pub revision: u8,
    pub items: Vec<Item>,
}

impl Simulator {
    /// Project-authored fixture; the seed selects a deterministic quantity offset.
    pub fn seeded(seed: u32) -> Self {
        let offset = seed % 3;
        Self {
            revision: 1,
            items: vec![
                Item {
                    id: 1,
                    name: "pencils",
                    quantity: 10 + offset,
                    category: None,
                },
                Item {
                    id: 2,
                    name: "notebooks",
                    quantity: 5 + offset,
                    category: None,
                },
                Item {
                    id: 3,
                    name: "erasers",
                    quantity: 7 + offset,
                    category: None,
                },
            ],
        }
    }

    /// Return a page and the next offset, if any.
    pub fn page(&self, offset: usize, limit: usize) -> (&[Item], Option<usize>) {
        assert!(limit > 0, "page size must be positive");
        let start = offset.min(self.items.len());
        let end = start.saturating_add(limit).min(self.items.len());
        (
            &self.items[start..end],
            (end < self.items.len()).then_some(end),
        )
    }

    /// Migrate the fixture to revision 2, adding a category to each item.
    pub fn revise(&mut self) {
        for item in &mut self.items {
            item.category = Some("stationery");
        }
        self.revision = 2;
    }

    /// Restart from an owned snapshot, without touching external state.
    pub fn restart(snapshot: Self) -> Self {
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> Simulator {
        let mut simulator = Simulator::seeded(42);
        let (first, next) = simulator.page(0, 2);
        assert_eq!(first.iter().map(|item| item.id).collect::<Vec<_>>(), [1, 2]);
        let (second, next) = simulator.page(next.unwrap(), 2);
        assert_eq!(second.iter().map(|item| item.id).collect::<Vec<_>>(), [3]);
        assert_eq!(next, None);
        simulator.revise();
        Simulator::restart(simulator.clone())
    }

    #[test]
    fn fixed_seed_is_repeatable_and_matches_expected_inventory() {
        let result = run();
        assert_eq!(result, run());
        assert_eq!(
            result,
            Simulator {
                revision: 2,
                items: vec![
                    Item {
                        id: 1,
                        name: "pencils",
                        quantity: 10,
                        category: Some("stationery")
                    },
                    Item {
                        id: 2,
                        name: "notebooks",
                        quantity: 5,
                        category: Some("stationery")
                    },
                    Item {
                        id: 3,
                        name: "erasers",
                        quantity: 7,
                        category: Some("stationery")
                    },
                ],
            }
        );
    }
}
