/// The first free solve by index, each time: what `solve_order` gives, by a scan from the first.
fn scanned(solves: &[(&[usize], &[usize])]) -> Result<Vec<usize>, Vec<usize>> {
    let n = solves.len();
    let after: Vec<Vec<usize>> = (0..n).map(|i| (0..n).filter(|&j| j != i && solves[i].1.iter().any(|k| solves[j].0.contains(k))).collect()).collect();
    let mut placed = vec![false; n];
    let mut order = Vec::new();
    while order.len() < n {
        match (0..n).find(|&i| !placed[i] && after[i].iter().all(|&j| placed[j])) {
            Some(i) => {
                placed[i] = true;
                order.push(i);
            }
            None => {
                let mut path = vec![(0..n).find(|&i| !placed[i]).unwrap()];
                loop {
                    let j = *after[*path.last().unwrap()].iter().find(|&&j| !placed[j]).unwrap();
                    if let Some(at) = path.iter().position(|&p| p == j) {
                        return Err(path.split_off(at));
                    }
                    path.push(j);
                }
            }
        }
    }
    Ok(order)
}

#[test]
fn solves_are_ordered_as_a_scan_from_the_first_orders_them() {
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut next = |m: u64| {
        seed = crate::graph::mix64(seed.wrapping_add(0x9e3779b97f4a7c15));
        (seed % m) as usize
    };
    let (mut cycles, mut orders) = (0, 0);
    for _ in 0..3000 {
        let n = 1 + next(12);
        let params = 1 + next(16) as u64;
        let sets: Vec<(Vec<usize>, Vec<usize>)> = (0..n).map(|_| ((0..next(3)).map(|_| next(params)).collect(), (0..next(4)).map(|_| next(params)).collect())).collect();
        let solves: Vec<(&[usize], &[usize])> = sets.iter().map(|(o, r)| (&o[..], &r[..])).collect();
        let want = scanned(&solves);
        (cycles, orders) = if want.is_ok() { (cycles, orders + 1) } else { (cycles + 1, orders) };
        assert_eq!(super::solve_order(&solves), want, "{sets:?}");
    }
    assert!(cycles > 100 && orders > 100, "both kinds tried: {cycles} cycles, {orders} orders");
}

#[test]
fn forms_without_rate_cases_still_run_the_requested_moments() {
    use super::{Doc, Form, Outcome, Registry, RunOpts};
    struct Moment;
    impl Outcome for Moment {}
    impl Form for Moment {
        fn name(&self) -> &str {
            "moment"
        }
        fn run(&self, _: &mut Doc, _: &ink_core::eval::Ctx, _: &RunOpts) -> crate::R<Box<dyn Outcome>> {
            Ok(Box::new(Moment))
        }
    }

    static EMPTY: Registry = Registry::new(&[]);
    let mut doc = Doc::load_str_in(&EMPTY, "", "moment", std::path::Path::new("."), &[]).unwrap();
    let at = [(doc.ctx(&[], 0.0).unwrap(), RunOpts::default())];
    let (moments, rates) = Moment.run_with_rates(&mut doc, &at, &[&[1.0]]).unwrap();
    assert_eq!(moments.len(), 1);
    assert!(rates.is_empty());
}
