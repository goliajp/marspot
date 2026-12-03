//! A set of account ids: one bit for every id an account can have, so
//! no account is ever left out whatever its number.

/// Account ids, any of 0 to 255.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ids([u64; 4]);

impl Ids {
    pub const NONE: Ids = Ids([0; 4]);

    pub fn has(&self, id: u8) -> bool {
        self.0[usize::from(id / 64)] & (1 << (id % 64)) != 0
    }

    pub fn add(&mut self, id: u8) {
        self.0[usize::from(id / 64)] |= 1 << (id % 64);
    }

    pub fn of(ids: &[u8]) -> Ids {
        let mut s = Ids::NONE;
        ids.iter().for_each(|i| s.add(*i));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_ids_hold_every_number_apart() {
        let s = Ids::of(&[0, 9, 10, 63, 64, 200, 255]);
        let got: Vec<u8> = (0..=255).filter(|i| s.has(*i)).collect();
        assert_eq!(got, [0, 9, 10, 63, 64, 200, 255]);
        assert!(!Ids::NONE.has(10));
    }
}
