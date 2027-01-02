use super::*;

#[test]
fn yrc_instrumental_and_gap() {
    let s = parse_yrc_full("[1000,1000](1000,1000,0)\u{266a}\n[3000,2000](3000,500,0)Alpha (4000,600,0)bravo", None);
    assert_no_orphan(&s);
}
