use win_sys::process::{Boost, PriorityBoost, priority_class};

/// One test: the class is the whole process's
#[test]
fn a_boost_is_granted_changed_and_taken_back() {
    let original = priority_class();
    let mut priority = PriorityBoost::default();
    let mut set = |boost| {
        let result = priority.set(boost);
        (result.is_ok(), priority.boost() == boost, priority_class())
    };
    // Back to the original class before anything is checked
    let seen = [
        None,
        Some(Boost::High),
        Some(Boost::High),
        Some(Boost::Realtime),
        Some(Boost::High),
        None,
        Some(Boost::Realtime),
        None,
        None,
        Some(Boost::AboveNormal),
        Some(Boost::AboveNormal),
        None,
    ]
    .map(&mut set);

    println!("Process priority class: original {original}, seen {seen:?}");
    assert!(seen.iter().all(|&(ok, kept, _)| ok && kept));
    let classes = seen.map(|(.., class)| class);
    for i in [0, 5, 7, 8, 11] {
        assert_eq!(classes[i], original, "step {i}");
    }
    // Realtime needs a privilege; Windows grants High without it
    let high = if original == "Realtime" { original } else { "High" };
    for i in [1, 2, 4] {
        assert_eq!(classes[i], high, "step {i}");
    }
    let above = if matches!(original, "Realtime" | "High") { original } else { "Above normal" };
    for i in [9, 10] {
        assert_eq!(classes[i], above, "step {i}");
    }
    for i in [3, 6] {
        assert!(matches!(classes[i], "Realtime" | "High"), "step {i}");
    }
}
