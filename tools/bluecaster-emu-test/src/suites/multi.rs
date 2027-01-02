//! Several headphones at once ([`crate::multi`]). The cases are in
//! [`super::multi_table`].

use super::multi_table::{ROWS, Row};
use super::{Needs, Suite};
use crate::case::{Case, Steps};

pub fn suite() -> Suite {
    let case = |row: &'static Row| {
        let name = row.name;
        // Its ports are free ones, which bluecaster-emu picks
        Case { name, folder: name.to_string(), skip: None, steps: Steps::Multi(row) }
    };
    Suite {
        name: "multi",
        title: "cases with several headphones",
        one_at_a_time: false,
        needs: Needs { controllers: true, headset: true, phone: true, decoder: true, ..Needs::default() },
        cases: ROWS.iter().map(case).collect(),
    }
}
